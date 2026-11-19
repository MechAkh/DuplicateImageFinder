"""Times V1's engine (scan_images over collect_files, no cache) on a folder.

Read-only for V1. Run with V1's venv python and -B:
    <V1>\\.venv\\Scripts\\python.exe -B probe\\img_throughput_v1.py <folder>
"""
import os
import sys
import time

V1_SRC = r"C:\Data\Software Setups\ClaudeCode\DuplicateImageFinder\src"
sys.dont_write_bytecode = True
sys.path.insert(0, V1_SRC)

from dupimage.engine import collect_files, scan_images  # noqa: E402


def main() -> None:
    folder = sys.argv[1]
    paths = list(collect_files([folder], True))
    t = time.perf_counter()
    infos, errors = scan_images(paths)
    s = time.perf_counter() - t
    print(f"V1: {len(paths)} files, {len(infos)} ok, {len(errors)} errors, "
          f"{s:.1f} s, {len(paths) / s:.1f} files/s, workers={max(2, min(16, (os.cpu_count() or 4) + 2))}")


if __name__ == "__main__":
    main()
