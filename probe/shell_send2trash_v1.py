"""Probe: what Send2Trash (the delete path of the earlier Python version,
retired) does with a file on a path without a Recycle Bin.

Creates one probe file in a fresh %TEMP% subfolder, calls send2trash on it
through \\\\localhost\\C$\\..., and reports whether the file is gone and whether
the Recycle Bin lists it (by original folder). Run with a Python that has
the Send2Trash package installed (for example a venv in probe\\.venv):

    probe\\.venv\\Scripts\\python.exe -B probe\\shell_send2trash_v1.py

The file is our own temp file, so a permanent loss is harmless.
"""

import os
import shutil
import subprocess
import tempfile

from send2trash import send2trash

base = tempfile.mkdtemp(prefix="dupshell_probe_v1_")
local = os.path.join(base, "v1 unc.txt")
with open(local, "w", encoding="utf-8") as fh:
    fh.write("v1")
unc = "\\\\localhost\\" + local[0] + "$" + local[2:]
print("unc path:", unc, "reachable:", os.path.exists(unc))

error = None
try:
    send2trash(unc)
except Exception as e:  # noqa: BLE001 - we report whatever happens
    error = repr(e)
print("send2trash raised:", error)
print("file still exists:", os.path.exists(local))

# Is it in the Recycle Bin? Match on the original folder (column 1).
script = (
    "$b=(New-Object -ComObject Shell.Application).NameSpace(0xA);"
    "foreach($i in @($b.Items())){$f=$b.GetDetailsOf($i,1);"
    "if($f -like '*dupshell_probe_v1_*'){Write-Output ($f+'|'+$i.Path)}}"
)
out = subprocess.run(
    ["powershell.exe", "-NoProfile", "-NonInteractive", "-Command", script],
    capture_output=True, text=True, creationflags=0x08000000, check=False)
hits = [line for line in out.stdout.splitlines() if line.strip()]
print("recycle bin entries for the probe folder:", hits if hits else "none")

shutil.rmtree(base, ignore_errors=True)
print("probe folder removed:", not os.path.exists(base))
