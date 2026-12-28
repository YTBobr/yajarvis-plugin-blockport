"""Package just the executable and manifest for one Linux target."""
import json
import sys
import zipfile
from pathlib import Path

arch, binary = sys.argv[1:]
data = json.loads(Path("plugin.json").read_text(encoding="utf-8"))
exe = Path(binary).read_bytes()
if exe[:4] != b"\x7fELF" or int.from_bytes(exe[18:20], "little") != {"arm64":183,"armv7":40}[arch]:
    raise SystemExit("Architecture mismatch")
data["arch"] = arch
out = Path("dist")
out.mkdir(exist_ok=True)
with zipfile.ZipFile(out/f"jarvis-plugin-{arch}.zip", "w", zipfile.ZIP_DEFLATED) as z:
    z.writestr("plugin.json",json.dumps(data,ensure_ascii=False))
    z.writestr("plugin",exe)
    helper = (out/("friend-arm64" if arch=="arm64" else "friend-arm")).read_bytes()
    if helper[:4]!=exe[:4] or helper[18:20]!=exe[18:20] or len(helper)+len(exe)>47<<20:
        raise SystemExit("Invalid Tailscale helper")
    z.writestr("friend",helper)
    z.write("link/LICENSE-tailscale","LICENSE-tailscale")
if (out/f"jarvis-plugin-{arch}.zip").stat().st_size>24<<20:
    raise SystemExit("Archive exceeds YaJarvis limit")
