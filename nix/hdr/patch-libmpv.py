"""Fix the vendored framebuffer ABI and expose its actual internal format.

libmpv's mpv_opengl_fbo has four ints. The pinned Rust wrapper supplies three
without repr(C), allowing libmpv to read beyond the allocation. Keep the
existing render method compatible and add an explicit-format method for GTK.
"""

import hashlib
import json
from pathlib import Path
import sys

root = Path(sys.argv[1]) / "source-git-0/libmpv2-5.0.3"
path = root / "src/mpv/render.rs"
source = path.read_text()
changes = [
    ("pub struct FBO {", "#[repr(C)]\npub struct FBO {"),
    ("    pub height: i32,\n}", "    pub height: i32,\n    pub internal_format: i32,\n}"),
    ("    pub fn render<GLContext>(&self, fbo: i32, width: i32, height: i32, flip: bool) -> Result<()> {",
     """    pub fn render<GLContext>(&self, fbo: i32, width: i32, height: i32, flip: bool) -> Result<()> {
        self.render_with_format::<GLContext>(fbo, width, height, flip, 0)
    }

    pub fn render_with_format<GLContext>(&self, fbo: i32, width: i32, height: i32, flip: bool, internal_format: i32) -> Result<()> {"""),
    ("FBO { fbo, width, height }", "FBO { fbo, width, height, internal_format }"),
]
for old, new in changes:
    assert source.count(old) == 1, (old, source.count(old))
    source = source.replace(old, new)
path.write_text(source)
checksum = root / ".cargo-checksum.json"
data = json.loads(checksum.read_text())
data["files"]["src/mpv/render.rs"] = hashlib.sha256(path.read_bytes()).hexdigest()
checksum.write_text(json.dumps(data))
