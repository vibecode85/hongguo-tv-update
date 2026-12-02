"""Expose the reference crate's playback helpers and add fetch_play_model.

Every rewrite is guarded so the patch is idempotent: the update-repo CI applies
it to whatever upstream HEAD is that day, and upstream may already have made a
helper public (a blind replace once produced "pub pub mod request;").
"""
import pathlib
import re

root = pathlib.Path(__file__).resolve().parent / "extern" / "hongguo-desktop"


def replace_once(text, before, after):
    return text.replace(before, after) if before in text else text


p = root / "crates/hongguo-api/src/client.rs"
s = p.read_text()
s = replace_once(s, "pub(crate) const SINFONLINEA_API_ORIGIN", "pub const SINFONLINEA_API_ORIGIN")
s = replace_once(s, "pub(crate) async fn api_call_playback_v5", "pub async fn api_call_playback_v5")
p.write_text(s)

p = root / "crates/hongguo-api/src/metasec/request.rs"
s = p.read_text()
s = replace_once(s, "pub(crate) async fn sign_playback", "pub async fn sign_playback")
p.write_text(s)

p = root / "crates/hongguo-api/src/metasec.rs"
s = p.read_text()
if "pub mod request;" not in s:
    s = replace_once(s, "mod request;", "pub mod request;")
s = replace_once(s, "pub(crate) use request::sign_playback;", "pub use request::sign_playback;")
p.write_text(s)

p = root / "crates/hongguo-api/src/play_url.rs"
s = p.read_text()
if "pub async fn fetch_play_model" not in s:
    anchor = "/// 单集取流（`/novel/player/video_model/v1/`）。"
    if anchor not in s:
        anchor = ""
    add = '''/// 取单集的原始 `video_model`（含 `video_list` / `fallback_api`）。
pub async fn fetch_play_model(
    vid: &str,
    content_type: i64,
    env: &super::client::ApiEnv,
) -> AppResult<Value> {
    register_content_type(vid, content_type);
    let payload = serde_json::to_vec(&crate::params::single_model_payload(vid, content_type))
        .map_err(|error| AppError::Media(error.to_string()))?;
    let bytes = crate::client::api_call_playback_v5(
        crate::client::SINFONLINEA_API_ORIGIN,
        crate::params::SINGLE_MODEL_PATH,
        payload,
        env,
    )
    .await?;
    let value = parse_model_response(&bytes)?.ok_or_else(|| {
        AppError::EmptyResponse(format!("取流空响应 vid={vid}（ct={content_type}）"))
    })?;
    let raw = value
        .pointer(&format!("/data/{vid}/video_model"))
        .and_then(Value::as_str)
        .or_else(|| value.pointer("/data/video_model").and_then(Value::as_str))
        .ok_or_else(|| AppError::StreamMiss(format!("响应没有 video_model vid={vid}")))?;
    serde_json::from_str(raw)
        .map_err(|e| AppError::Media(format!("video_model 解析失败: {e}")))
}

'''
    s = s.replace(anchor, add + anchor, 1) if anchor else s + "\n" + add
    p.write_text(s)
print("patched reference crate")

# One comment page is 100 rows instead of the official 10: the TV list pages by
# page size and 10 meant ten "more" presses for the same content. The server
# accepts the larger count.
p = root / "crates/hongguo-api/src/danmaku/comments.rs"
s = p.read_text()
s = replace_once(s, '"count": 10,', '"count": 100,')
p.write_text(s)


# The official client moves ahead of the reference implementation. From
# 2026-12-02 the source silently rejects the 7.4.3.32 identity: registration and
# detail/episodes still work, but every play request comes back HTTP 200 with an
# empty body (the reference's own issue #12 described the same "old fingerprint
# silently rejected" behaviour). Re-stamp the identity constants to the current
# official build so query / register template / UA / manifest codes stay
# consistent with each other.
p = root / "crates/hongguo-signer/src/device.rs"
s = p.read_text()
s = re.sub(r"APP_VERSION_CODE: u64 = \d+", "APP_VERSION_CODE: u64 = 74732", s)
s = re.sub(r'APP_VERSION_CODE_STR: &str = "\d+"', 'APP_VERSION_CODE_STR: &str = "74732"', s)
s = re.sub(r'APP_VERSION_NAME: &str = "[^"]+"', 'APP_VERSION_NAME: &str = "7.4.7.32"', s)
s = re.sub(r"REGISTER_VERSION_CODE: u64 = \d+", "REGISTER_VERSION_CODE: u64 = 74732", s)
s = re.sub(r'REGISTER_VERSION_CODE_STR: &str = "\d+"', 'REGISTER_VERSION_CODE_STR: &str = "74732"', s)
s = re.sub(r'REGISTER_VERSION_NAME: &str = "[^"]+"', 'REGISTER_VERSION_NAME: &str = "7.4.7.32"', s)
p.write_text(s)
