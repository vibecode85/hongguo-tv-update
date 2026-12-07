//! Line-oriented sidecar for the Go core: one JSON request per line in, one
//! JSON response per line out. It signs with the current official client
//! generation (MetaSec v5 + Medusa v5) and returns the raw `video_model`
//! so the Go core keeps its own codec/fallback logic.

use std::io::{BufRead, Write};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// lvguo returns `{"code":0,"data":{vid:node}}` where node.video_model is the
/// JSON string the Go core's own parser expects. Hand back that inner object so
/// video_list / encrypt_info.spade_a / fallback_api land where it looks for them.
fn lvguo_video_model(raw: &Value, vid: &str) -> Option<Value> {
    let data = raw.get("data")?;
    let node = match data.get(vid) {
        Some(node) => node,
        None => data,
    };
    match node.get("video_model") {
        Some(Value::String(text)) => serde_json::from_str(text).ok(),
        Some(inner @ Value::Object(_)) => Some(inner.clone()),
        _ => Some(node.clone()),
    }
}

#[tokio::main]
async fn main() {
    // Play signing moved to X-Argus/X-Ladon; lvguo-core has a working
    // implementation. Its init builds its own runtime and the media server
    // calls block_on, so it must run on a blocking thread, never inside the
    // tokio runtime of this process.
    let lvguo = {
        // The app user cannot write /data/local/tmp on Android, so default the
        // lvguo data dir next to this binary (inside the app's files dir).
        let data_dir = std::env::var("HONGGUO_SIDECAR_DATA").unwrap_or_else(|_| {
            std::env::current_exe()
                .ok()
                .and_then(|exe| exe.parent().map(|dir| dir.join("lvguo")))
                .map(|dir| dir.to_string_lossy().into_owned())
                .unwrap_or_else(|| "/data/local/tmp/hongguo-sidecar".to_string())
        });
        tokio::task::spawn_blocking(move || {
            let _ = std::fs::create_dir_all(&data_dir);
            let mut cfg = lvguo_core::config::CoreInitConfig::default();
            cfg.data_dir = data_dir;
            cfg.host_kind = "custom".into();
            match lvguo_core::runtime::init_core(cfg) {
                Ok(core) => Some(core),
                Err(e) => {
                    eprintln!("lvguo init: {e}");
                    None
                }
            }
        })
        .await
        .ok()
        .flatten()
    };

    let stdin = std::io::stdin();
    let mut out = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let request: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(e) => {
                let _ = writeln!(out, "{}", json!({"ok": false, "error": format!("bad json: {e}")}));
                let _ = out.flush();
                continue;
            }
        };
        // The Go host owns the account session; pass its cookie through so
        // account-scoped fields (follow state, paywall) match the UI.
        let cookie = request
            .get("cookie")
            .and_then(Value::as_str)
            .unwrap_or("");
        // Two tasks share this process: "episodes" pulls the official episode
        // table (numerical vids), everything else resolves one stream model.
        // Keeping the episode table here means an id/endpoint change shipped
        // upstream reaches the TVs through sidecar.json, without a new APK.
        if request.get("task").and_then(Value::as_str) == Some("episodes") {
            let series_id = request
                .get("series_id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if series_id.is_empty() {
                let _ = writeln!(out, "{}", json!({"ok": false, "error": "missing series_id"}));
                let _ = out.flush();
                continue;
            }
            // lvguo-core owns the whole client now: detail() already returns the
            // episode table, so the sidecar no longer needs the reference crate
            // for it.
            let outcome = match lvguo.clone() {
                Some(core) => {
                    let sid = series_id.clone();
                    let ck = cookie.to_string();
                    match tokio::task::spawn_blocking(move || {
                        core.rt.block_on(core.content.detail(&ck, &sid))
                    })
                    .await
                    {
                        Ok(inner) => inner,
                        Err(e) => Err(format!("blocking task failed: {e}")),
                    }
                }
                None => Err("lvguo core is not initialised".to_string()),
            };
            match outcome {
                Ok(detail) => {
                    let episodes: Vec<Value> = detail
                        .episodes
                        .iter()
                        .map(|episode| {
                            json!({
                                "index": episode.index,
                                "vid": episode.vid,
                                "duration": episode.duration
                            })
                        })
                        .collect();
                    let payload = json!({
                        "ok": true,
                        "task": "episodes",
                        "series_id": if detail.id.is_empty() { series_id } else { detail.id },
                        "title": detail.title,
                        "cover": detail.cover,
                        "content_type": 1004,
                        "episodes": episodes
                    });
                    let _ = writeln!(out, "{payload}");
                }
                Err(e) => {
                    let _ = writeln!(out, "{}", json!({"ok": false, "error": format!("episodes: {e}")}));
                }
            }
            let _ = out.flush();
            continue;
        }
        // Comments (one page) and replies (one page) for the discussion panel.
        // Read-only and stateless, like danmaku.
        if matches!(
            request.get("task").and_then(Value::as_str),
            Some("comments") | Some("replies")
        ) {
            let task = request.get("task").and_then(Value::as_str).unwrap_or("comments");
            let group_id = request.get("vid").and_then(Value::as_str).unwrap_or("");
            let book_id = request.get("series_id").and_then(Value::as_str).unwrap_or("");
            let comment_id = request.get("comment_id").and_then(Value::as_str).unwrap_or("");
            let cursor = request.get("cursor").and_then(Value::as_str).unwrap_or("");
            if group_id.is_empty() || book_id.is_empty() {
                let _ = writeln!(out, "{}", json!({"ok": false, "error": "missing vid/series_id"}));
                let _ = out.flush();
                continue;
            }
            let ck = cookie.to_string();
            let gid = group_id.to_string();
            let bid = book_id.to_string();
            let cid = comment_id.to_string();
            let cur = cursor.to_string();
            let outcome = match lvguo.clone() {
                Some(core) => {
                    let task = task.to_string();
                    match tokio::task::spawn_blocking(move || {
                        if task == "comments" {
                            core.rt.block_on(core.content.comments(&ck, &bid, &gid, &cur))
                        } else {
                            core.rt.block_on(core.content.comment_replies(&ck, &bid, &gid, &cid, &cur))
                        }
                    })
                    .await
                    {
                        Ok(inner) => inner,
                        Err(e) => Err(format!("blocking task failed: {e}")),
                    }
                }
                None => Err("lvguo core is not initialised".to_string()),
            };
            let payload = match outcome {
                Ok(value) => {
                    let items: Vec<Value> = value
                        .get("items")
                        .and_then(Value::as_array)
                        .map(|rows| {
                            rows.iter()
                                .map(|item| {
                                    json!({
                                        "id": item.get("id").cloned().unwrap_or(Value::Null),
                                        "text": item.get("text").cloned().unwrap_or(Value::Null),
                                        "user_id": "",
                                        "user_name": item.get("user").cloned().unwrap_or(Value::Null),
                                        "avatar": item.get("avatar").cloned().unwrap_or(Value::Null),
                                        "created": item.get("created").cloned().unwrap_or(Value::Null),
                                        "likes": item.get("likes").cloned().unwrap_or(Value::Null),
                                        "replies": item.get("replyCount").cloned().unwrap_or(Value::Null),
                                        "liked": item.get("liked").cloned().unwrap_or(Value::Null),
                                        "score": "",
                                        "score_suffix": ""
                                    })
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    json!({
                        "ok": true,
                        "task": task,
                        "items": items,
                        "total": value.get("total").cloned().unwrap_or(json!(0)),
                        "has_more": value.get("has_more").cloned().unwrap_or(json!(false)),
                        "cursor": value.get("cursor").cloned().unwrap_or(json!(""))
                    })
                }
                Err(e) => json!({"ok": false, "error": format!("{task}: {e}")}),
            };
            let _ = writeln!(out, "{payload}");
            let _ = out.flush();
            continue;
        }
        // Danmaku windows: commentapi with comment_type=20, one window per call.
        // Danmaku windows: commentapi with comment_type=20, one window per call.
        // The parameter shape moves with the official client, so it lives here
        // (sidecar.json) instead of the Go core.
        if request.get("task").and_then(Value::as_str) == Some("danmaku") {
            let group_id = request.get("vid").and_then(Value::as_str).unwrap_or("");
            let book_id = request.get("series_id").and_then(Value::as_str).unwrap_or("");
            if group_id.is_empty() || book_id.is_empty() {
                let _ = writeln!(out, "{}", json!({"ok": false, "error": "missing vid/series_id"}));
                let _ = out.flush();
                continue;
            }
            let start = request.get("start").and_then(Value::as_i64).unwrap_or(0);
            let duration = request.get("duration").and_then(Value::as_i64).unwrap_or(600_000);
            let cursor = request.get("cursor").and_then(Value::as_str).unwrap_or("").to_string();
            let ck = cookie.to_string();
            let gid = group_id.to_string();
            let bid = book_id.to_string();
            let outcome = match lvguo.clone() {
                Some(core) => match tokio::task::spawn_blocking(move || {
                    let owned = std::collections::HashSet::new();
                    core.rt.block_on(core.content.danmaku_page(
                        &ck, &bid, &gid, start, duration, 500, &cursor, "", &owned,
                    ))
                })
                .await
                {
                    Ok(inner) => inner,
                    Err(e) => Err(format!("blocking task failed: {e}")),
                },
                None => Err("lvguo core is not initialised".to_string()),
            };
            match outcome {
                Ok(page) => {
                    let items: Vec<Value> = page
                        .items
                        .iter()
                        .map(|d| {
                            json!({
                                "id": d.id,
                                "text": d.text,
                                "offset_ms": d.offset_ms,
                                "digg_count": d.likes
                            })
                        })
                        .collect();
                    let payload = json!({
                        "ok": true,
                        "task": "danmaku",
                        "items": items,
                        "has_more": page.has_more,
                        "cursor": page.cursor
                    });
                    let _ = writeln!(out, "{payload}");
                }
                Err(e) => {
                    let _ = writeln!(out, "{}", json!({"ok": false, "error": format!("danmaku: {e}")}));
                }
            }
            let _ = out.flush();
            continue;
        }
        // Series detail: title/cover/intro/episodes/actors from lvguo-core's
        // official client (the web page is no longer part of any critical path).
        if request.get("task").and_then(Value::as_str) == Some("detail") {
            let series_id = request
                .get("series_id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if series_id.is_empty() {
                let _ = writeln!(out, "{}", json!({"ok": false, "error": "missing series_id"}));
                let _ = out.flush();
                continue;
            }
            let ck = cookie.to_string();
            let sid = series_id.clone();
            let outcome = match lvguo.clone() {
                Some(core) => match tokio::task::spawn_blocking(move || {
                    core.rt.block_on(core.content.detail(&ck, &sid))
                })
                .await
                {
                    Ok(inner) => inner,
                    Err(e) => Err(format!("blocking task failed: {e}")),
                },
                None => Err("lvguo core is not initialised".to_string()),
            };
            match outcome {
                Ok(detail) => {
                    let episodes: Vec<Value> = detail
                        .episodes
                        .iter()
                        .map(|episode| {
                            json!({
                                "index": episode.index,
                                "vid": episode.vid,
                                "duration": episode.duration
                            })
                        })
                        .collect();
                    let resolved = if detail.id.is_empty() { series_id.clone() } else { detail.id.clone() };
                    let actors: Vec<Value> = detail
                        .actors
                        .iter()
                        .map(|name| json!({"id": "", "name": name, "avatar": ""}))
                        .collect();
                    let payload = json!({
                        "ok": true,
                        "task": "detail",
                        "series_id": resolved,
                        "title": detail.title,
                        "cover": detail.cover,
                        "content_type": 1004,
                        "follow_count": 0,
                        "episode_count": episodes.len(),
                        "episodes": episodes,
                        "intro": detail.intro,
                        "tags": if detail.tag.is_empty() { Vec::<String>::new() } else { detail.tag.split(',').map(|t| t.trim().to_string()).collect::<Vec<_>>() },
                        "play_count": detail.plays,
                        // The Go host types these as numbers; lvguo only has the
                        // display string for heat, so report 0 instead of a string.
                        "hot_score": 0,
                        "update_frequency": "",
                        "series_status": 0,
                        "episode_total_count": detail.count,
                        "actors": actors
                    });
                    let _ = writeln!(out, "{payload}");
                }
                Err(e) => {
                    let _ = writeln!(out, "{}", json!({"ok": false, "error": format!("detail: {e}")}));
                }
            }
            let _ = out.flush();
            continue;
        }
        // Generic signed passthrough for the reading domain (history, progress,
        // bookshelf, ugc action state, detail preload). The Go host owns the flow
        // and payloads; lvguo owns the device profile and the signature.
        if request.get("task").and_then(Value::as_str) == Some("reading") {
            let path = request.get("path").and_then(Value::as_str).unwrap_or("").to_string();
            if path.is_empty() {
                let _ = writeln!(out, "{}", json!({"ok": false, "error": "missing path"}));
                let _ = out.flush();
                continue;
            }
            let method = request
                .get("method")
                .and_then(Value::as_str)
                .unwrap_or("GET")
                .to_uppercase();
            let query: Vec<(String, String)> = request
                .get("query")
                .and_then(Value::as_object)
                .map(|map| {
                    map.iter()
                        .map(|(key, value)| {
                            let text = value.as_str().map(str::to_string).unwrap_or_else(|| value.to_string());
                            (key.clone(), text)
                        })
                        .collect()
                })
                .unwrap_or_default();
            let body = request.get("body").cloned();
            let ck = cookie.to_string();
            let outcome = match lvguo.clone() {
                Some(core) => match tokio::task::spawn_blocking(move || {
                    core.rt.block_on(core.content.raw_signed(&ck, &path, &method, &query, body.as_ref()))
                })
                .await
                {
                    Ok(inner) => inner,
                    Err(e) => Err(format!("blocking task failed: {e}")),
                },
                None => Err("lvguo core is not initialised".to_string()),
            };
            match outcome {
                Ok(value) => {
                    let payload = json!({"ok": true, "status": 200, "body": value.to_string()});
                    let _ = writeln!(out, "{payload}");
                }
                Err(e) => {
                    let _ = writeln!(out, "{}", json!({"ok": false, "error": format!("reading: {e}")}));
                }
            }
            let _ = out.flush();
            continue;
        }
        let vid = request
            .get("vid")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if vid.is_empty() {
            let _ = writeln!(out, "{}", json!({"ok": false, "error": "missing vid"}));
            let _ = out.flush();
            continue;
        }
        let content_type = request
            .get("content_type")
            .and_then(Value::as_u64)
            .unwrap_or(1004) as i64;
        // Play is resolved by lvguo-core: its single-episode v5 request carries
        // the X-Argus/X-Ladon signature the source now requires, and its raw
        // response (video_list + encrypt_info.spade_a) is exactly what the Go
        // core's own parser expects. The sidecar therefore returns the same
        // "model" JSON it always did.
        // 合集（album）里的视频会被单集线路拒绝（业务码 101000）；依次试
        // 单集 / 视频 tab / 动态 / 旧线路，返回第一个能解析出模型的原始响应。
        let outcome = match lvguo.clone() {
            Some(core) => {
                let vid = vid.clone();
                match tokio::task::spawn_blocking(move || {
                    let mut errors: Vec<String> = Vec::new();
                    let attempts: Vec<(&'static str, Result<Value, String>)> = vec![
                        ("single", core.rt.block_on(core.content.play_single(&vid))),
                        // UGC/creator-album uploads need the video content type
                        // (1001); lvguo's play_single does not send it and the
                        // source answers 101000.
                        ("typed", core.rt.block_on(core.content.raw_signed(
                            "",
                            "/novel/player/video_model/v1/",
                            "POST",
                            &[],
                            Some(&json!({
                                "video_id": vid,
                                "content_type": content_type,
                                "biz_param": {
                                    "video_platform": 1024,
                                    "need_all_video_definition": true,
                                    "use_os_player": false,
                                    "video_id_type": 1,
                                    "from_video_id": "",
                                    "device_level": 3,
                                    "source": 4,
                                    "need_mp4_align": false,
                                    "detail_page_version": 0,
                                    "use_server_dns": false
                                }
                            })),
                        ))),
                        ("videotab", core.rt.block_on(core.content.play_video_tab(&vid))),
                        ("dynamic", core.rt.block_on(core.content.play_multi_model(&vid, "player"))),
                        ("legacy", core.rt.block_on(core.content.play_multi_model(&vid, ""))),
                    ];
                    for (route, result) in attempts {
                        match result {
                            Ok(raw) => {
                                if lvguo_video_model(&raw, &vid).is_some() {
                                    return Ok((route, raw));
                                }
                                errors.push(format!("{route}: model empty"));
                            }
                            Err(e) => errors.push(format!("{route}: {e}")),
                        }
                    }
                    Err(errors.join("; "))
                })
                .await
                {
                    Ok(inner) => inner,
                    Err(e) => Err(format!("blocking task failed: {e}")),
                }
            }
            None => Err("lvguo core is not initialised".to_string()),
        };
        match outcome {
            Ok((route, raw)) => match lvguo_video_model(&raw, &vid) {
                Some(model) => {
                    let payload = json!({"ok": true, "route": route, "model": model.to_string()});
                    let _ = writeln!(out, "{payload}");
                }
                None => {
                    let _ = writeln!(out, "{}", json!({"ok": false, "error": "play: model missing"}));
                }
            },
            Err(e) => {
                let _ = writeln!(out, "{}", json!({"ok": false, "error": format!("play: {e}")}));
            }
        }
        let _ = out.flush();
    }
}
