"""Expose the raw single-episode play model from the lvguo-core reference.

lvguo-core (GPL-3.0) implements the X-Argus/X-Ladon play signing that the source
started requiring on 2026-12-02. `Content::play_single` already returns the raw
`{"code":0,"data":{vid:data}}` blob (video_list + encrypt_info.spade_a), which is
exactly what the Go core's own model parser consumes, so only its visibility has
to change. Kept idempotent: upstream may make it public on its own.
"""
import pathlib

root = pathlib.Path(__file__).resolve().parent / "extern" / "lvguo-core"
p = root / "core/src/upstream/content.rs"
s = p.read_text()
before = "    async fn play_single(&self, vid: &str) -> Result<Value, String> {"
after = "    pub async fn play_single(&self, vid: &str) -> Result<Value, String> {"
if before in s:
    s = s.replace(before, after, 1)
    p.write_text(s)
    print("patched lvguo play_single visibility")
else:
    print("lvguo play_single already public (or moved)")

# Album (合集) videos are rejected by the single-episode route (business code
# 101000); the video-tab / multi-model routes accept them. Expose them so the
# sidecar can fall back instead of giving up on the first route.
for before, after in [
    ("    async fn play_video_tab(&self, vid: &str) -> Result<Value, String> {",
     "    pub async fn play_video_tab(&self, vid: &str) -> Result<Value, String> {"),
    ("    async fn play_multi_model(&self, vid: &str, dr_scene: &str) -> Result<Value, String> {",
     "    pub async fn play_multi_model(&self, vid: &str, dr_scene: &str) -> Result<Value, String> {"),
]:
    if before in s:
        s = s.replace(before, after, 1)
        print("patched", before.strip().split("(")[0])
    else:
        print("already public:", before.strip().split("(")[0])

# Adapter for the sidecar's `reading` passthrough: the Go core owns the paths and
# payloads (history/progress/bookshelf/ugc state/detail preload), lvguo owns the
# device profile and the X-Argus/X-Ladon signature. Expose one generic signed
# call so the sidecar can drop the reference crate entirely.
adapter = '''
    /// Generic signed request for the sidecar's reading passthrough.
    pub async fn raw_signed(
        &self,
        cookie: &str,
        path: &str,
        method: &str,
        query: &[(String, String)],
        body: Option<&Value>,
    ) -> Result<Value, String> {
        let dev = self.devices.get().await?;
        let profile = &self.cfg.device_profile;
        let signer = PlaybackSigner::new(&dev.id, &profile.version_name)?;
        let host = "api5-normal-sinfonlinea.fqnovel.com";
        let method = method.trim().to_uppercase();
        let raw = if method == "POST" {
            body.map(|b| serde_json::to_vec(b))
                .transpose()
                .map_err(|e| e.to_string())?
        } else {
            None
        };
        let mut p: Vec<(String, String)> = vec![
            ("device_platform".into(), "android".into()),
            ("os".into(), "android".into()),
            ("ssmix".into(), "a".into()),
            ("_rticket".into(), "0".into()),
            ("cdid".into(), dev.cdid.clone()),
            ("channel".into(), profile.channel.clone()),
            ("aid".into(), "8662".into()),
            ("app_name".into(), "novelread".into()),
            ("version_code".into(), profile.version_code.clone()),
            ("version_name".into(), profile.version_name.clone()),
            ("manifest_version_code".into(), profile.version_code.clone()),
            ("update_version_code".into(), profile.version_code.clone()),
            ("resolution".into(), profile.resolution.clone()),
            ("dpi".into(), profile.dpi.clone()),
            ("device_type".into(), profile.device_type.clone()),
            ("device_brand".into(), profile.device_brand.clone()),
            ("language".into(), "zh".into()),
            ("os_api".into(), profile.os_api.clone()),
            ("os_version".into(), profile.os_version.clone()),
            ("ac".into(), "wifi".into()),
            ("host_abi".into(), "arm64-v8a".into()),
            ("dragon_device_type".into(), "phone".into()),
            ("pv_player".into(), profile.version_code.clone()),
            ("compliance_status".into(), "0".into()),
            ("need_personal_recommend".into(), "1".into()),
            ("player_so_load".into(), "1".into()),
            ("is_android_pad_screen".into(), "0".into()),
            ("rom_version".into(), profile.rom_version.clone()),
            ("iid".into(), dev.iid.clone()),
            ("device_id".into(), dev.id.clone()),
        ];
        if !dev.egdi.is_empty() {
            set_param(&mut p, "klink_egdi", &dev.egdi);
        }
        for (k, v) in query {
            set_param(&mut p, k, v);
        }
        let endpoint = format!("https://{host}{path}");
        let signed = signer.sign_mobile_v5(&endpoint, &p, raw.as_deref(), now_ms(), None)?;
        let mut h: Vec<(String, String)> = vec![
            ("User-Agent".into(), profile.ua.clone()),
            ("Accept".into(), "application/json".into()),
        ];
        if raw.is_some() {
            h.push(("Content-Type".into(), "application/json".into()));
        }
        for (k, v) in signed.headers {
            if raw.is_none()
                && (k.eq_ignore_ascii_case("Content-Type") || k.eq_ignore_ascii_case("x-ss-stub"))
            {
                continue;
            }
            h.push((k, v));
        }
        if !cookie.is_empty() {
            h.push(("Cookie".into(), cookie.to_string()));
        }
        let r = do_request(&self.http, &method, &signed.url, &h, raw.as_deref()).await?;
        r.json().map_err(|e| e.to_string())
    }

'''
anchor = "    pub async fn detail(&self, cookie: &str, id: &str) -> Result<Detail, String> {"
if "pub async fn raw_signed" not in s:
    if anchor not in s:
        raise SystemExit("lvguo detail anchor moved; update apply_lvguo_patch.py")
    s = s.replace(anchor, adapter + anchor, 1)
    p.write_text(s)
    print("patched lvguo raw_signed adapter")
else:
    print("lvguo raw_signed adapter already applied")
