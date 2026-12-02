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
