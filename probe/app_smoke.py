"""Smoke test of the built app, dist\\DuplicateImageFinder.exe, over CDP.

    py -3 -B probe\\app_smoke.py [--window-pos X,Y]

It opens the app's window, so it is run by hand, never from an automatic
test run. --window-pos puts the
window at these physical screen coordinates (default 100,100); the app
then neither restores nor saves its window state.

Steps: generate the test pictures (cargo example app_make_images), start the
exe as a direct child with --window-pos and
WebView2 remote debugging on port 9341, then over the Chrome DevTools
Protocol: the Tauri API is there and the UI is not in mock mode, no CSP
violation, start_scan and its scan-finished, get_results has 2 groups, a
thumbnail is served as a JPEG, the UI shows the groups, a screenshot to
probe\\out\\app_smoke.png, and delete_files + undo_delete checked on disk.
Then find by image: resolve_drop_image, the picked preview over
thumb.localhost/picked/<token> (and 404 for an unknown token), the UI's
"Find by image" mode (#mode-image, #query-sec, the scan button text), a
start_scan with queryImage = a1_original.jpg whose result is GROUP_A with
the search image first, the UI showing that one group (no tick on the search
image), a screenshot to probe\\out\\app_smoke_query.png (never copied to
docs), and delete_files refusing the search image while a2_copy.jpg is
recycled and restored by undo_delete. Then copy and cut: copy_files puts
a2 + a3 on the clipboard (read back by a hidden PowerShell), a cut keeps the
search image, a4_half.png is moved away by Python (a stand-in paste) and
sync_missing drops it; the clipboard is cleared at the end. Then WM_CLOSE, a kill after 5 s, and the temp folder is deleted. When every
step passed and the page text shows no path under the user's profile, the
capture is copied to docs\\screenshot.png (the pictures live under
C:\\Windows\\Temp for this, when that folder is writable).

Standard library only: the websocket client is a minimal one below.
Exit code 0 = every check passed.
"""

from __future__ import annotations

import argparse
import base64
import ctypes
import ctypes.wintypes as wt
import hashlib
import json
import os
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import time
import urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
EXE = os.path.join(ROOT, "dist", "DuplicateImageFinder.exe")
OUT = os.path.join(ROOT, "probe", "out")
DOCS_SHOT = os.path.join(ROOT, "docs", "screenshot.png")
VERSION = "2.4.0"
PORT = 9341
# Where the app's window goes (--window-pos X,Y on the command line).
WINDOW_POS = "100,100"
# The UI shows full folder paths and docs\screenshot.png is public, so the
# pictures go under a temp base whose path holds no user name.
PUBLIC_TEMP = r"C:\Windows\Temp"
NO_WINDOW = subprocess.CREATE_NO_WINDOW
GROUP_A = ["a1_original.jpg", "a2_copy.jpg", "a3_reencode.jpg", "a4_half.png"]
GROUP_B = ["b1_original.png", "b2_copy.jpg"]

failures: list[str] = []
# Set by drive(): the page capture, and whether its visible text is free of
# the user's profile path (only then may it become docs\screenshot.png).
shot_png: str | None = None
shot_private_ok = False


def step(name: str, ok: bool, detail: str = "") -> None:
    print(f"[{'PASS' if ok else 'FAIL'}] {name}" + (f": {detail}" if detail else ""), flush=True)
    if not ok:
        failures.append(name)


# ---------------------------------------------------------------- websocket


class WebSocket:
    """A minimal RFC 6455 client: text frames, fragmentation, ping/pong."""

    def __init__(self, url: str, timeout: float = 30.0) -> None:
        assert url.startswith("ws://")
        hostport, _, path = url[5:].partition("/")
        host, _, port = hostport.partition(":")
        self.sock = socket.create_connection((host, int(port or 80)), timeout=timeout)
        key = base64.b64encode(os.urandom(16)).decode()
        req = (
            f"GET /{path} HTTP/1.1\r\nHost: {hostport}\r\nUpgrade: websocket\r\n"
            f"Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\n"
            "Sec-WebSocket-Version: 13\r\n\r\n"
        )
        self.sock.sendall(req.encode())
        head = b""
        while b"\r\n\r\n" not in head:
            chunk = self.sock.recv(4096)
            if not chunk:
                raise ConnectionError("websocket handshake: connection closed")
            head += chunk
        head, _, self.buf = head.partition(b"\r\n\r\n")
        if b" 101 " not in head.split(b"\r\n", 1)[0]:
            raise ConnectionError(f"websocket handshake: {head[:200]!r}")
        accept = base64.b64encode(
            hashlib.sha1((key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").encode()).digest()
        )
        if accept not in head:
            raise ConnectionError("websocket handshake: bad accept key")

    def _read(self, n: int) -> bytes:
        while len(self.buf) < n:
            chunk = self.sock.recv(max(65536, n - len(self.buf)))
            if not chunk:
                raise ConnectionError("websocket closed")
            self.buf += chunk
        out, self.buf = self.buf[:n], self.buf[n:]
        return out

    def _send_frame(self, opcode: int, data: bytes) -> None:
        head = bytes([0x80 | opcode])
        n = len(data)
        if n < 126:
            head += bytes([0x80 | n])
        elif n < 65536:
            head += bytes([0x80 | 126]) + struct.pack(">H", n)
        else:
            head += bytes([0x80 | 127]) + struct.pack(">Q", n)
        mask = os.urandom(4)
        body = bytes(b ^ mask[i % 4] for i, b in enumerate(data))
        self.sock.sendall(head + mask + body)

    def send(self, text: str) -> None:
        self._send_frame(0x1, text.encode())

    def recv(self) -> str:
        message = b""
        while True:
            b0, b1 = self._read(2)
            opcode, fin = b0 & 0x0F, b0 & 0x80
            n = b1 & 0x7F
            if n == 126:
                (n,) = struct.unpack(">H", self._read(2))
            elif n == 127:
                (n,) = struct.unpack(">Q", self._read(8))
            mask = self._read(4) if b1 & 0x80 else None
            data = self._read(n)
            if mask:
                data = bytes(b ^ mask[i % 4] for i, b in enumerate(data))
            if opcode == 0x9:  # ping
                self._send_frame(0xA, data)
                continue
            if opcode == 0x8:
                raise ConnectionError("websocket closed by peer")
            if opcode in (0x0, 0x1, 0x2):
                message += data
                if fin:
                    return message.decode("utf-8", "replace")

    def close(self) -> None:
        try:
            self._send_frame(0x8, b"")
            self.sock.close()
        except OSError:
            pass


class Cdp:
    """One CDP page session. Events are kept in a list for later checks."""

    def __init__(self, ws_url: str) -> None:
        self.ws = WebSocket(ws_url)
        self.next_id = 0
        self.events: list[dict] = []

    def call(self, method: str, params: dict | None = None, timeout: float = 60.0) -> dict:
        self.next_id += 1
        mid = self.next_id
        self.ws.send(json.dumps({"id": mid, "method": method, "params": params or {}}))
        self.ws.sock.settimeout(timeout)
        while True:
            msg = json.loads(self.ws.recv())
            if msg.get("id") == mid:
                if "error" in msg:
                    raise RuntimeError(f"{method}: {msg['error']}")
                return msg.get("result", {})
            if "method" in msg:
                self.events.append(msg)

    def pump(self, seconds: float) -> None:
        """Collects events for a while."""
        end = time.time() + seconds
        while time.time() < end:
            self.ws.sock.settimeout(max(0.05, end - time.time()))
            try:
                msg = json.loads(self.ws.recv())
            except (TimeoutError, socket.timeout):
                return
            if "method" in msg:
                self.events.append(msg)

    def eval(self, expr: str, timeout: float = 60.0):
        r = self.call(
            "Runtime.evaluate",
            {"expression": expr, "awaitPromise": True, "returnByValue": True},
            timeout,
        )
        if "exceptionDetails" in r:
            d = r["exceptionDetails"]
            text = d.get("exception", {}).get("description") or d.get("text")
            raise RuntimeError(f"JS error: {text}")
        return r.get("result", {}).get("value")

    def wait_for(self, expr: str, timeout: float, what: str):
        end = time.time() + timeout
        while time.time() < end:
            try:
                v = self.eval(expr, 10)
                if v:
                    return v
            except RuntimeError:
                pass
            time.sleep(0.25)
        raise TimeoutError(what)


# ---------------------------------------------------------------- windows

user32 = ctypes.WinDLL("user32", use_last_error=True)
EnumWindowsProc = ctypes.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)
user32.EnumWindows.argtypes = [EnumWindowsProc, wt.LPARAM]
user32.GetWindowThreadProcessId.argtypes = [wt.HWND, ctypes.POINTER(wt.DWORD)]
user32.PostMessageW.argtypes = [wt.HWND, wt.UINT, wt.WPARAM, wt.LPARAM]
user32.IsWindowVisible.argtypes = [wt.HWND]
user32.GetWindowRect.argtypes = [wt.HWND, ctypes.POINTER(wt.RECT)]
user32.GetClassNameW.argtypes = [wt.HWND, wt.LPWSTR, ctypes.c_int]
WM_CLOSE = 0x0010


def windows_of(pid: int) -> list[int]:
    found: list[int] = []

    def cb(hwnd, _lparam):
        owner = wt.DWORD()
        user32.GetWindowThreadProcessId(hwnd, ctypes.byref(owner))
        if owner.value == pid and user32.IsWindowVisible(hwnd):
            found.append(hwnd)
        return True

    user32.EnumWindows(EnumWindowsProc(cb), 0)
    return found


def window_rect(hwnd: int) -> tuple[int, int, int, int]:
    r = wt.RECT()
    user32.GetWindowRect(hwnd, ctypes.byref(r))
    return r.left, r.top, r.right, r.bottom


# ---------------------------------------------------------------- helpers


def cargo_env() -> dict:
    env = dict(os.environ)
    env["CARGO_TARGET_DIR"] = os.path.join(ROOT, "target")
    env.setdefault("CARGO_BUILD_JOBS", "4")
    cargo_bin = os.path.join(os.path.expanduser("~"), ".cargo", "bin")
    env["PATH"] = env.get("PATH", "") + os.pathsep + cargo_bin
    return env


def make_images(folder: str) -> None:
    env = cargo_env()
    # CreateProcess looks the program up on this process's PATH, not env's.
    cargo = shutil.which("cargo", path=env["PATH"]) or "cargo"
    r = subprocess.run(
        [cargo, "run", "--quiet", "-p", "dupapp", "--example", "app_make_images", "--", folder],
        cwd=ROOT,
        env=env,
        capture_output=True,
        text=True,
        creationflags=NO_WINDOW,
    )
    if r.returncode != 0:
        raise RuntimeError(f"app_make_images failed: {r.stderr[-2000:]}")


def page_target(timeout: float) -> str:
    end = time.time() + timeout
    last = None
    while time.time() < end:
        try:
            with urllib.request.urlopen(f"http://127.0.0.1:{PORT}/json/list", timeout=2) as resp:
                targets = json.load(resp)
            for t in targets:
                if t.get("type") == "page" and "tauri.localhost" in t.get("url", ""):
                    return t["webSocketDebuggerUrl"]
            last = targets
        except OSError as e:
            last = e
        time.sleep(0.25)
    raise TimeoutError(f"no CDP page target on port {PORT}: {last}")


def invoke(cdp: Cdp, cmd: str, args: dict | None = None):
    return cdp.eval(
        f"window.__TAURI__.core.invoke({json.dumps(cmd)}, {json.dumps(args or {})})"
    )


def sha(path: str) -> str:
    with open(path, "rb") as f:
        return hashlib.sha256(f.read()).hexdigest()


CSP_HOOK = """
window.__cspv = [];
document.addEventListener('securitypolicyviolation', e => {
  window.__cspv.push(e.violatedDirective + ' ' + e.blockedURI);
});
"""


def run(tmp: str) -> None:
    images = os.path.join(tmp, "images")
    make_images(images)
    step("generate pictures", len(os.listdir(images)) == 9, images)

    if any(windows_of_name()):
        raise RuntimeError("DuplicateImageFinder.exe is already running; close it first")

    env = dict(os.environ)
    env["WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS"] = f"--remote-debugging-port={PORT}"
    proc = subprocess.Popen([EXE, f"--window-pos={WINDOW_POS}"], env=env, cwd=tmp)
    try:
        drive(proc, images)
    finally:
        close(proc)


def windows_of_name() -> list[str]:
    r = subprocess.run(
        ["tasklist", "/FI", "IMAGENAME eq DuplicateImageFinder.exe", "/FO", "CSV", "/NH"],
        capture_output=True,
        text=True,
        creationflags=NO_WINDOW,
    )
    return [l for l in r.stdout.splitlines() if "DuplicateImageFinder.exe" in l]


def drive(proc: subprocess.Popen, images: str) -> None:
    global shot_png, shot_private_ok
    cdp = Cdp(page_target(30))
    cdp.call("Page.enable")
    cdp.call("Network.enable")
    cdp.call("Page.addScriptToEvaluateOnNewDocument", {"source": CSP_HOOK})
    cdp.call("Page.reload", {"ignoreCache": True})
    cdp.wait_for(
        "!!(window.__TAURI__ && document.readyState === 'complete' && window.__cspv)",
        30,
        "page load after reload",
    )
    time.sleep(1.0)

    has_api = cdp.eval("typeof window.__TAURI__.core.invoke === 'function'")
    # api.js exports isMock; the mock backend's app_info says "(mock)" in the
    # version, which the brand shows.
    mock = cdp.eval(
        "import(new URL('js/api.js', location.href).href).then(m => m.isMock)"
    )
    brand = cdp.wait_for(
        "document.getElementById('app-version')?.textContent || ''", 15, "brand version text"
    )
    origin = cdp.eval("location.origin")
    step(
        "Tauri API present, not mock mode",
        bool(has_api) and mock is False and "mock" not in brand.lower(),
        f"origin {origin}, isMock {mock}, brand {brand!r}",
    )
    fatal = cdp.eval("!!document.getElementById('fatal')")
    step("no backend-missing page (#fatal)", not fatal)
    step("brand shows the version", brand == f"Version {VERSION}", repr(brand))

    end = time.time() + 6
    hwnds: list[int] = []
    while time.time() < end and not hwnds:
        hwnds = [h for h in windows_of(proc.pid) if class_name(h) == "Tauri Window"]
        time.sleep(0.2)
    rects = [window_rect(h) for h in hwnds]
    step("window shown on the internal display", any(r[0] >= 2600 for r in rects), str(rects))

    info = invoke(cdp, "app_info")
    step("app_info", isinstance(info, dict) and info.get("version") == VERSION, json.dumps(info))

    # The scan, with the finished event caught in the page.
    cdp.eval(
        "window.__smokeFinished = null;"
        "window.__TAURI__.event.listen('scan-finished', e => { window.__smokeFinished = e.payload; })"
        ".then(() => true)"
    )
    request = {
        "folders": [images],
        "recursive": True,
        "minMatch": 90,
        "matchTransforms": False,
        "useCache": True,
    }
    started = invoke(cdp, "start_scan", {"request": request})
    fin = cdp.wait_for("window.__smokeFinished", 120, "scan-finished")
    step(
        "start_scan + scan-finished",
        fin.get("scanId") == started.get("scanId") and fin.get("status") == "completed",
        json.dumps(fin)[:300],
    )

    res = invoke(cdp, "get_results")
    names = {f["id"]: f["name"] for f in res["files"]}
    groups = sorted(
        [[names[m["fileId"]] for m in g["members"]] for g in res["groups"]]
    )
    want = sorted([GROUP_A, GROUP_B])
    got = sorted([[g[0]] + sorted(g[1:]) for g in groups])
    step("get_results: 2 groups, right references", got == want, json.dumps(got))
    ids = {v: k for k, v in names.items()}
    scan_id = res["scanId"]

    # UI renders the groups; its thumbnails come over thumb.localhost.
    cdp.wait_for(
        "document.querySelectorAll('#glist section.group').length || 0", 20, "group sections"
    )
    cdp.pump(1.0)
    heads = cdp.eval("document.querySelectorAll('#glist section.group').length")
    step("UI shows the groups", heads == 2, f"{heads} #glist section.group")
    tiles = cdp.eval(
        "[...document.querySelectorAll('#glist .tile[data-id]')].map(t => +t.dataset.id)"
    )
    want_ids = sorted(ids[n] for n in GROUP_A + GROUP_B)
    step(
        "UI shows a tile per file",
        len(tiles) == 6 and sorted(tiles) == want_ids,
        f"{len(tiles)} .tile[data-id]: {sorted(tiles)}",
    )
    cdp.pump(2.0)
    thumbs = [
        e["params"]
        for e in cdp.events
        if e["method"] == "Network.responseReceived"
        and e["params"]["response"]["url"].startswith("http://thumb.localhost/")
    ]
    ok_thumbs = [t for t in thumbs if t["response"]["status"] == 200]
    detail = f"{len(ok_thumbs)}/{len(thumbs)} thumbnail responses 200"
    jpeg = False
    if ok_thumbs:
        t = next(
            (t for t in ok_thumbs if t["response"].get("mimeType") == "image/jpeg"), ok_thumbs[0]
        )
        body = cdp.call("Network.getResponseBody", {"requestId": t["requestId"]})
        raw = base64.b64decode(body["body"]) if body.get("base64Encoded") else body["body"].encode()
        hdrs = {k.lower(): v for k, v in t["response"]["headers"].items()}
        jpeg = raw[:3] == b"\xff\xd8\xff" and hdrs.get("content-type") == "image/jpeg"
        detail += f"; {t['response']['url']} {hdrs.get('content-type')} {hdrs.get('cache-control')}"
    step("thumbnail is a JPEG", jpeg, detail)
    expect = f"http://thumb.localhost/{scan_id}/"
    step("thumbnail URL form", any(t["response"]["url"].startswith(expect) for t in thumbs), expect)

    cspv = cdp.eval("window.__cspv")
    step("no CSP violations", cspv == [], json.dumps(cspv))

    # The scan's toast (5 s) would cover the results; wait it out, best effort.
    try:
        cdp.wait_for("!document.querySelector('.toast')", 10, "toasts gone")
    except TimeoutError:
        pass
    text = cdp.eval("document.body.innerText") or ""
    profile = os.path.expanduser("~").lower()
    shot_private_ok = profile not in text.lower()
    shot = cdp.call("Page.captureScreenshot", {"format": "png"})
    os.makedirs(OUT, exist_ok=True)
    png = os.path.join(OUT, "app_smoke.png")
    with open(png, "wb") as f:
        f.write(base64.b64decode(shot["data"]))
    step("screenshot", os.path.getsize(png) > 1000, png)
    shot_png = png

    # Delete + undo, checked on disk.
    victims = ["a2_copy.jpg", "a3_reencode.jpg"]
    paths = [os.path.join(images, n) for n in victims]
    before = {p: sha(p) for p in paths}
    rep = invoke(cdp, "delete_files", {"fileIds": [ids[n] for n in victims]})
    gone = all(not os.path.exists(p) for p in paths)
    step(
        "delete_files",
        sorted(rep["deleted"]) == sorted(ids[n] for n in victims) and gone and rep["undoDepth"] == 1,
        json.dumps(rep),
    )
    in_bin = bin_items_under(images)
    step("deleted files are in the Recycle Bin", len(in_bin) == 2, json.dumps(in_bin))
    un = invoke(cdp, "undo_delete")
    back = all(os.path.exists(p) and sha(p) == before[p] for p in paths)
    step(
        "undo_delete restores byte-identical files",
        back and not un["failed"] and un["undoDepth"] == 0,
        json.dumps(un),
    )
    left = bin_items_under(images)
    step("nothing left in the Recycle Bin", not left, json.dumps(left))

    by_image(cdp, images, request)
    cdp.ws.close()


def picked_load(cdp: Cdp, url: str) -> tuple[bool, int | None, str | None]:
    """Loads a picked preview the way the UI does, through an <img>: the CSP
    has no thumb.localhost in connect-src, so fetch() would be blocked.
    Returns (loaded, HTTP status, content type) from the CDP network events."""
    loaded = cdp.eval(
        "new Promise(res => { const i = new Image();"
        " i.onload = () => res(i.naturalWidth > 0); i.onerror = () => res(false);"
        f" i.src = {json.dumps(url)}; }})",
        30,
    )
    cdp.pump(0.5)
    hit = [
        e["params"]["response"]
        for e in cdp.events
        if e["method"] == "Network.responseReceived" and e["params"]["response"]["url"] == url
    ]
    if not hit:
        return bool(loaded), None, None
    hdrs = {k.lower(): v for k, v in hit[-1].get("headers", {}).items()}
    return bool(loaded), hit[-1]["status"], hdrs.get("content-type") or hit[-1].get("mimeType")


def by_image(cdp: Cdp, images: str, request: dict) -> None:
    """Find by image, through the real UI where it can be driven."""
    a1 = os.path.join(images, "a1_original.jpg")

    picked = invoke(cdp, "resolve_drop_image", {"paths": [images, a1]})
    ok = (
        isinstance(picked, dict)
        and str(picked.get("path", "")).lower().endswith("a1_original.jpg")
        and isinstance(picked.get("token"), int)
    )
    step("resolve_drop_image", ok, json.dumps(picked))
    token = picked.get("token") if ok else 0

    url = f"http://thumb.localhost/picked/{token}?w=256"
    loaded, status, ctype = picked_load(cdp, url)
    bad = f"http://thumb.localhost/picked/{token + 100000}?w=256"
    bad_loaded, bad_status, _ = picked_load(cdp, bad)
    step(
        "picked thumbnail",
        loaded and status == 200 and str(ctype).startswith("image/")
        and not bad_loaded and bad_status == 404,
        f"loaded via <img> (CSP connect-src has no thumb.localhost): {status} {ctype}; "
        f"unknown token: loaded {bad_loaded}, {bad_status}",
    )

    # The UI's mode switch; no search image is chosen in the UI (that needs
    # the native dialog or a real drop), so the scan button asks for one.
    cdp.eval("document.getElementById('mode-image').click(); true")
    time.sleep(0.3)
    ui = cdp.eval(
        "(() => { const s = document.getElementById('query-sec'),"
        " q = document.getElementById('query-slot'), b = document.getElementById('scan-btn');"
        " return { secHidden: s.hidden, slotShown: !!(q.offsetWidth || q.offsetHeight),"
        " text: b.textContent.trim(), disabled: b.disabled }; })()"
    )
    step(
        "by-image mode shows the image slot",
        ui and not ui["secHidden"] and ui["slotShown"]
        and ui["text"] == "Choose an image" and ui["disabled"],
        json.dumps(ui),
    )

    cdp.eval("window.__smokeFinished = null; true")
    q_request = dict(request, queryImage=a1)
    started = invoke(cdp, "start_scan", {"request": q_request})
    fin = cdp.wait_for("window.__smokeFinished", 120, "scan-finished (by image)")
    res = invoke(cdp, "get_results")
    names = {f["id"]: f["name"] for f in res["files"]}
    qid = res.get("queryFileId")
    groups = res.get("groups", [])
    detail = json.dumps(
        {
            "status": fin.get("status"),
            "queryImage": res.get("queryImage"),
            "queryFileId": qid,
            "groups": [[(names.get(m["fileId"]), m.get("reference")) for m in g["members"]] for g in groups],
        }
    )[:400]
    ok = (
        fin.get("scanId") == started.get("scanId")
        and fin.get("status") == "completed"
        and str(res.get("queryImage") or "").lower().endswith("a1_original.jpg")
        and len(groups) == 1
    )
    if ok:
        members = groups[0]["members"]
        first = members[0]
        rest = sorted(names[m["fileId"]] for m in members[1:])
        ok = (
            first["fileId"] == qid
            and first.get("reference") is True
            and names[first["fileId"]] == "a1_original.jpg"
            and rest == sorted(GROUP_A[1:])
            and not any(names[m["fileId"]] in GROUP_B for m in members)
        )
    step("find by image: matches of a1_original.jpg", ok, detail)
    ids = {v: k for k, v in names.items()}

    # The UI loads the result itself on scan-finished.
    try:
        cdp.wait_for(
            "document.querySelectorAll('#glist section.group').length === 1"
            " && document.querySelectorAll('#glist .tile[data-id]').length === 4",
            20,
            "by-image group in the UI",
        )
    except TimeoutError:
        pass
    view = cdp.eval(
        "(() => { const t = [...document.querySelectorAll('#glist .tile[data-id]')];"
        " return { groups: document.querySelectorAll('#glist section.group').length,"
        " tiles: t.map(x => ({ id: +x.dataset.id, tick: !!x.querySelector('.tick') })),"
        " summary: document.getElementById('summary')?.innerText || '' }; })()"
    )
    tiles = view["tiles"] if view else []
    step(
        "UI shows the by-image result",
        bool(view)
        and view["groups"] == 1
        and len(tiles) == 4
        and tiles[0]["id"] == qid
        and not tiles[0]["tick"]
        and all(t["tick"] for t in tiles[1:])
        and "a1_original.jpg" in view["summary"],
        json.dumps(view)[:400],
    )

    try:
        cdp.wait_for("!document.querySelector('.toast')", 10, "toasts gone")
    except TimeoutError:
        pass
    shot = cdp.call("Page.captureScreenshot", {"format": "png"})
    png = os.path.join(OUT, "app_smoke_query.png")
    with open(png, "wb") as f:
        f.write(base64.b64decode(shot["data"]))
    step("screenshot (by image)", os.path.getsize(png) > 1000, png)

    # The search image is refused; the match goes to the Recycle Bin.
    a2 = os.path.join(images, "a2_copy.jpg")
    a2_id = ids.get("a2_copy.jpg")
    before = sha(a2)
    rep = invoke(cdp, "delete_files", {"fileIds": [qid, a2_id]})
    refused = rep.get("refused", [])
    step(
        "search image is refused, match is deleted",
        rep.get("deleted") == [a2_id]
        and any(r.get("fileId") == qid and r.get("reason") == "the search image is kept" for r in refused)
        and os.path.exists(a1)
        and not os.path.exists(a2),
        json.dumps(rep),
    )
    un = invoke(cdp, "undo_delete")
    left = bin_items_under(images)
    step(
        "undo after by-image delete",
        os.path.exists(a2) and sha(a2) == before and not un["failed"] and not left,
        json.dumps(un) + f"; left in bin: {json.dumps(left)}",
    )

    try:
        clipboard_steps(cdp, images, ids, qid)
    finally:
        clear_clipboard()


def powershell(script: str) -> subprocess.CompletedProcess:
    """A hidden Windows PowerShell (STA, for the clipboard), UTF-8 output."""
    return subprocess.run(
        [
            "powershell.exe",
            "-NoProfile",
            "-NonInteractive",
            "-Sta",
            "-Command",
            "[Console]::OutputEncoding = [Text.Encoding]::UTF8; " + script,
        ],
        capture_output=True,
        encoding="utf-8",
        errors="replace",
        creationflags=NO_WINDOW,
    )


def clipboard_files() -> list[str]:
    r = powershell("Get-Clipboard -Format FileDropList | ForEach-Object { $_.FullName }")
    return [l.strip() for l in r.stdout.splitlines() if l.strip()]


def clear_clipboard() -> None:
    """No temp path stays on the user's clipboard."""
    powershell("Set-Clipboard -Value ' '")


def clipboard_steps(cdp: Cdp, images: str, ids: dict, qid) -> None:
    """copy_files, a cut that keeps the search image, and sync_missing after
    a stand-in paste (a move by Python). The by-image result is current and
    every file is back on disk."""
    a2_id, a3_id, a4_id = ids.get("a2_copy.jpg"), ids.get("a3_reencode.jpg"), ids.get("a4_half.png")
    want = [os.path.join(images, n).lower() for n in ("a2_copy.jpg", "a3_reencode.jpg")]

    rep = invoke(cdp, "copy_files", {"fileIds": [a2_id, a3_id], "cut": False})
    on_clip = clipboard_files()
    step(
        "copy_files puts the files on the clipboard",
        isinstance(rep, dict)
        and rep.get("copied") == [a2_id, a3_id]
        and rep.get("cut") is False
        and [p.lower() for p in on_clip] == want,
        json.dumps(rep) + f"; clipboard: {json.dumps(on_clip)}",
    )

    rep = invoke(cdp, "copy_files", {"fileIds": [qid, a2_id], "cut": True})
    skipped = rep.get("skipped", []) if isinstance(rep, dict) else []
    step(
        "cut skips the search image",
        isinstance(rep, dict)
        and rep.get("copied") == [a2_id]
        and rep.get("cut") is True
        and any(s.get("fileId") == qid and s.get("reason") == "the search image is kept" for s in skipped),
        json.dumps(rep),
    )

    # A paste elsewhere, done by Python: the file leaves the scanned folder.
    pasted = os.path.join(os.path.dirname(images), "pasted")
    os.makedirs(pasted, exist_ok=True)
    shutil.move(os.path.join(images, "a4_half.png"), os.path.join(pasted, "a4_half.png"))
    gone = invoke(cdp, "sync_missing")
    res = invoke(cdp, "get_results")
    listed = [f["id"] for f in res.get("files", [])] if isinstance(res, dict) else []
    step(
        "sync_missing drops a moved file",
        gone == [a4_id] and a4_id not in listed and qid in listed,
        f"sync_missing {json.dumps(gone)}; files {json.dumps(listed)}",
    )


def bin_items_under(folder: str) -> list[str]:
    """$I files in this user's Recycle Bin on the folder's drive whose
    original path lies under `folder`."""
    drive = os.path.splitdrive(folder)[0] + "\\"
    root = os.path.join(drive, "$Recycle.Bin")
    needle = folder.lower().encode("utf-16-le")
    hits: list[str] = []
    try:
        sids = os.listdir(root)
    except OSError:
        return hits
    for sid in sids:
        try:
            names = os.listdir(os.path.join(root, sid))
        except OSError:
            continue  # another user's bin
        for n in names:
            if not n.startswith("$I"):
                continue
            p = os.path.join(root, sid, n)
            try:
                with open(p, "rb") as f:
                    if needle in f.read().lower():
                        hits.append(p)
            except OSError:
                pass
    return hits


def class_name(hwnd: int) -> str:
    buf = ctypes.create_unicode_buffer(256)
    user32.GetClassNameW(hwnd, buf, 256)
    return buf.value


def close(proc: subprocess.Popen) -> None:
    # Only the app window: a WM_CLOSE to tao's hidden "Tao Thread Event
    # Target" window (or the single-instance window) breaks the event loop,
    # and the process then never exits.
    for h in windows_of(proc.pid):
        if class_name(h) == "Tauri Window":
            user32.PostMessageW(h, WM_CLOSE, 0, 0)
    try:
        proc.wait(5)
        step("closed by WM_CLOSE", True, f"exit code {proc.returncode}")
    except subprocess.TimeoutExpired:
        subprocess.run(
            ["taskkill", "/PID", str(proc.pid), "/T", "/F"],
            capture_output=True,
            creationflags=NO_WINDOW,
        )
        proc.wait(10)
        step("closed by WM_CLOSE", False, "killed after 5 s")


def make_temp() -> str:
    """A temp folder under PUBLIC_TEMP when it is writable, else the normal
    temp folder (then the docs screenshot is not refreshed)."""
    try:
        return tempfile.mkdtemp(prefix="dif_smoke_", dir=PUBLIC_TEMP)
    except OSError:
        return tempfile.mkdtemp(prefix="dif_smoke_")


def parse_args() -> None:
    global WINDOW_POS
    p = argparse.ArgumentParser(description="Smoke test of the built app.")
    p.add_argument(
        "--window-pos",
        default=WINDOW_POS,
        metavar="X,Y",
        help=f"physical screen position of the app's window (default {WINDOW_POS})",
    )
    a = p.parse_args()
    x, _, y = a.window_pos.partition(",")
    try:
        int(x)
        int(y)
    except ValueError:
        p.error(f"--window-pos needs X,Y, got {a.window_pos!r}")
    WINDOW_POS = f"{int(x)},{int(y)}"


def main() -> int:
    parse_args()
    if not os.path.isfile(EXE):
        print(f"missing {EXE}: run build.bat first")
        return 2
    tmp = make_temp()
    print(f"image folder base: {tmp}", flush=True)
    try:
        run(tmp)
    except Exception as e:  # noqa: BLE001 - report any failure as a step
        step("smoke run", False, f"{type(e).__name__}: {e}")
    finally:
        for _ in range(10):
            try:
                shutil.rmtree(tmp)
                break
            except OSError:
                time.sleep(0.5)
        step("temp folder deleted", not os.path.exists(tmp), tmp)
    if failures or not shot_png:
        print(f"docs screenshot not refreshed: a step failed ({DOCS_SHOT})")
    elif not shot_private_ok:
        print(f"docs screenshot not refreshed: the page shows the profile path ({DOCS_SHOT})")
    else:
        shutil.copyfile(shot_png, DOCS_SHOT)
        print(f"docs screenshot refreshed: {DOCS_SHOT}")
    print("RESULT:", "PASS" if not failures else f"FAIL ({', '.join(failures)})")
    return 0 if not failures else 1


if __name__ == "__main__":
    sys.exit(main())
