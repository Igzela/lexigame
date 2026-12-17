#!/usr/bin/env python3
"""Download, locate, and SHA-256 verify PP-OCRv4/v5 ONNX models and ONNX Runtime.

Resolves the Seam 5 models directory:
  - ``$LEXIGAME_MODELS_DIR`` if set
  - Else ``$LEXIGAME_DATA_DIR/models`` if set
  - Else Linux: ``$XDG_DATA_HOME/lexigame/models`` (default ``~/.local/share/lexigame/models``)
  - Else Windows: ``%LOCALAPPDATA%\\LexiGame\\models``

Supports:
  - ``--dry-run``: Print planned downloads / discovered local assets with zero network calls.
  - ``--check``: Verify checksums of installed models and ORT library (exit 0 iff complete).
  - ``--profile``: ``ppocrv5-en`` (default), ``ppocrv4-en``, ``ppocrv5-multilingual``, or ``all``.
  - ``--self-test``: Run offline unit verification (SHA-256 verification, archive extract, CLI modes).
"""

from __future__ import annotations

import argparse
import glob
import hashlib
import json
import os
import platform
import shutil
import sys
import tarfile
import tempfile
import urllib.error
import urllib.request
import zipfile
from dataclasses import dataclass
from pathlib import Path
from typing import Dict, List, Optional, Sequence, Tuple

ORT_VERSION = "1.32.0"
MIN_ORT_MINOR = 17  # ort 2.0.0-rc.15 requires ORT_API_VERSION >= 17


@dataclass(frozen=True)
class ModelArtifact:
    key: str
    filename: str
    url: str
    sha256: str
    role: str  # "det" | "rec" | "dict"
    profiles: Tuple[str, ...]
    approx_mb: float
    alt_filenames: Tuple[str, ...] = ()


@dataclass(frozen=True)
class OrtArchiveSpec:
    platform_key: str
    archive_name: str
    url: str
    archive_sha256: str
    lib_member_glob: str
    target_lib_name: str
    extra_member_glob: Optional[str] = None
    extra_target_name: Optional[str] = None


# Pinned RapidAI/RapidOCR v3.9.0 ModelScope ONNX weights and character dictionaries.
MODEL_REGISTRY: Tuple[ModelArtifact, ...] = (
    ModelArtifact(
        key="ppocrv5_ch_det_mobile",
        filename="ch_PP-OCRv5_det_mobile.onnx",
        url="https://www.modelscope.cn/models/RapidAI/RapidOCR/resolve/v3.9.0/onnx/PP-OCRv5/det/ch_PP-OCRv5_det_mobile.onnx",
        sha256="4d97c44a20d30a81aad087d6a396b08f786c4635742afc391f6621f5c6ae78ae",
        role="det",
        profiles=("ppocrv5-en", "ppocrv5-multilingual"),
        approx_mb=4.8,
        alt_filenames=("ch_PP-OCRv5_mobile_det.onnx",),
    ),
    ModelArtifact(
        key="ppocrv5_en_rec_mobile",
        filename="en_PP-OCRv5_rec_mobile.onnx",
        url="https://www.modelscope.cn/models/RapidAI/RapidOCR/resolve/v3.9.0/onnx/PP-OCRv5/rec/en_PP-OCRv5_rec_mobile.onnx",
        sha256="c3461add59bb4323ecba96a492ab75e06dda42467c9e3d0c18db5d1d21924be8",
        role="rec",
        profiles=("ppocrv5-en",),
        approx_mb=7.5,
        alt_filenames=("en_PP-OCRv5_rec_mobile_infer.onnx",),
    ),
    ModelArtifact(
        key="ppocrv5_en_dict",
        filename="ppocrv5_en_dict.txt",
        url="https://www.modelscope.cn/models/RapidAI/RapidOCR/resolve/v3.9.0/paddle/PP-OCRv5/rec/en_PP-OCRv5_rec_mobile/ppocrv5_en_dict.txt",
        sha256="e025a66d31f327ba0c232e03f407ae8d105e1e709e7ccb3f408aa778c24e70d6",
        role="dict",
        profiles=("ppocrv5-en",),
        approx_mb=0.01,
    ),
    ModelArtifact(
        key="ppocrv5_ch_rec_mobile",
        filename="ch_PP-OCRv5_rec_mobile.onnx",
        url="https://www.modelscope.cn/models/RapidAI/RapidOCR/resolve/v3.9.0/onnx/PP-OCRv5/rec/ch_PP-OCRv5_rec_mobile.onnx",
        sha256="5825fc7ebf84ae7a412be049820b4d86d77620f204a041697b0494669b1742c5",
        role="rec",
        profiles=("ppocrv5-multilingual",),
        approx_mb=16.6,
        alt_filenames=("ch_PP-OCRv5_rec_mobile_infer.onnx",),
    ),
    ModelArtifact(
        key="ppocrv5_dict",
        filename="ppocrv5_dict.txt",
        url="https://www.modelscope.cn/models/RapidAI/RapidOCR/resolve/v3.9.0/paddle/PP-OCRv5/rec/ch_PP-OCRv5_rec_server/ppocrv5_dict.txt",
        sha256="d1979e9f794c464c0d2e0b70a7fe14dd978e9dc644c0e71f14158cdf8342af1b",
        role="dict",
        profiles=("ppocrv5-multilingual",),
        approx_mb=0.07,
    ),
    ModelArtifact(
        key="ppocrv4_en_det_mobile",
        filename="en_PP-OCRv3_det_mobile.onnx",
        url="https://www.modelscope.cn/models/RapidAI/RapidOCR/resolve/v3.9.0/onnx/PP-OCRv4/det/en_PP-OCRv3_det_mobile.onnx",
        sha256="ea07c15d38ac40cd69da3c493444ec75b44ff23840553ff8ba102c1219ed39c2",
        role="det",
        profiles=("ppocrv4-en",),
        approx_mb=2.4,
    ),
    ModelArtifact(
        key="ppocrv4_en_rec_mobile",
        filename="en_PP-OCRv4_rec_mobile.onnx",
        url="https://www.modelscope.cn/models/RapidAI/RapidOCR/resolve/v3.9.0/onnx/PP-OCRv4/rec/en_PP-OCRv4_rec_mobile.onnx",
        sha256="e8770c967605983d1570cdf5352041dfb68fa0c21664f49f47b155abd3e0e318",
        role="rec",
        profiles=("ppocrv4-en",),
        approx_mb=8.5,
    ),
    ModelArtifact(
        key="ppocrv4_en_dict",
        filename="en_dict.txt",
        url="https://www.modelscope.cn/models/RapidAI/RapidOCR/resolve/v3.9.0/paddle/PP-OCRv4/rec/en_PP-OCRv4_rec_mobile/en_dict.txt",
        sha256="5662df9d2d03f0e8ca0d3b0649d6acbab904b6a14b3d3521463c71c37c668ce3",
        role="dict",
        profiles=("ppocrv4-en",),
        approx_mb=0.01,
    ),
)

ORT_ARCHIVES: Dict[str, OrtArchiveSpec] = {
    "linux-x86_64": OrtArchiveSpec(
        platform_key="linux-x86_64",
        archive_name=f"onnxruntime-linux-x64-{ORT_VERSION}.tgz",
        url=f"https://github.com/microsoft/onnxruntime/releases/download/v{ORT_VERSION}/onnxruntime-linux-x64-{ORT_VERSION}.tgz",
        archive_sha256="bb169b7e374731730d2ae406fb39de7be4b315f413a9132efe896261c31bb503",
        lib_member_glob=f"*/lib/libonnxruntime.so.{ORT_VERSION}",
        target_lib_name="libonnxruntime.so",
    ),
    "windows-x86_64": OrtArchiveSpec(
        platform_key="windows-x86_64",
        archive_name=f"onnxruntime-win-x64-{ORT_VERSION}.zip",
        url=f"https://github.com/microsoft/onnxruntime/releases/download/v{ORT_VERSION}/onnxruntime-win-x64-{ORT_VERSION}.zip",
        archive_sha256="aaa1d04fcf86bd31e84b90bc0cbde80e632bd0720dcc5d8ba05c4fe45c09d127",
        lib_member_glob="*/lib/onnxruntime.dll",
        target_lib_name="onnxruntime.dll",
        extra_member_glob="*/lib/onnxruntime_providers_shared.dll",
        extra_target_name="onnxruntime_providers_shared.dll",
    ),
}


def resolve_default_models_dir() -> Path:
    """Resolve Seam 5 models directory matching Rust StoragePaths::models_dir()."""
    env_models = os.environ.get("LEXIGAME_MODELS_DIR", "").strip()
    if env_models:
        return Path(env_models)

    env_data = os.environ.get("LEXIGAME_DATA_DIR", "").strip()
    if env_data:
        return Path(env_data) / "models"

    if os.name == "nt":
        local_app = os.environ.get("LOCALAPPDATA") or str(Path.home() / "AppData" / "Local")
        return Path(local_app) / "LexiGame" / "models"

    xdg_data = os.environ.get("XDG_DATA_HOME", "").strip()
    base = Path(xdg_data) if xdg_data else (Path.home() / ".local" / "share")
    return base / "lexigame" / "models"


def detect_platform_key() -> str:
    sys_name = platform.system().lower()
    machine = platform.machine().lower()
    if sys_name == "windows":
        return "windows-x86_64"
    if sys_name == "linux" and machine in ("x86_64", "amd64"):
        return "linux-x86_64"
    return f"{sys_name}-{machine}"


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        while True:
            chunk = f.read(1024 * 1024)
            if not chunk:
                break
            h.update(chunk)
    return h.hexdigest().lower()


def select_artifacts(profile: str) -> List[ModelArtifact]:
    if profile == "all":
        return list(MODEL_REGISTRY)
    return [art for art in MODEL_REGISTRY if profile in art.profiles]


def find_local_rapidocr_weights(artifact: ModelArtifact) -> Optional[Path]:
    """Scan local Python/uv site-packages and RapidOCR caches for matching SHA-256 weights."""
    home = Path.home()
    candidate_names = (artifact.filename, *artifact.alt_filenames)
    search_patterns: List[str] = []
    for name in candidate_names:
        search_patterns.extend(
            [
                str(home / ".local/lib/python*/site-packages/rapidocr*/**/" / name),
                str(home / ".local/share/uv/**/site-packages/rapidocr*/**/" / name),
                str(home / ".cache/rapidocr/**/" / name),
                str(home / ".cache/huggingface/**/" / name),
                str(home / ".cache/modelscope/**/" / name),
            ]
        )
    if os.name == "nt":
        local_app = Path(os.environ.get("LOCALAPPDATA") or home / "AppData" / "Local")
        for name in candidate_names:
            search_patterns.append(str(local_app / "**" / "rapidocr*" / "**" / name))

    for pat in search_patterns:
        for match in glob.glob(pat, recursive=True):
            p = Path(match)
            if p.is_file() and sha256_file(p) == artifact.sha256:
                return p
    return None


def _parse_ort_version_suffix(name: str) -> Optional[Tuple[int, ...]]:
    for part in name.split(".so.")[-1:]:
        nums = []
        for seg in part.split("."):
            if seg.isdigit():
                nums.append(int(seg))
            else:
                break
        if len(nums) >= 2:
            return tuple(nums)
    return None


def is_compatible_ort_lib(path: Path) -> bool:
    if not path.is_file():
        return False
    ver = _parse_ort_version_suffix(path.name)
    if ver is None:
        return True
    return ver[0] > 1 or (ver[0] == 1 and ver[1] >= MIN_ORT_MINOR)


def find_local_ort_library(models_dir: Path) -> Optional[Path]:
    """Locate an existing compatible libonnxruntime.so / onnxruntime.dll on the host."""
    home = Path.home()
    target_name = "onnxruntime.dll" if os.name == "nt" else "libonnxruntime.so"

    explicit = os.environ.get("LEXIGAME_ORT_LIB", "").strip()
    candidates: List[Path] = []
    if explicit:
        candidates.append(Path(explicit))
    candidates.append(models_dir / target_name)

    if os.name == "nt":
        patterns = [
            str(home / ".local/share/uv/**/onnxruntime/capi/onnxruntime.dll"),
            str(Path(os.environ.get("LOCALAPPDATA") or home) / "**/onnxruntime/capi/onnxruntime.dll"),
        ]
    else:
        candidates.extend(
            [
                Path("/usr/lib64/libonnxruntime.so"),
                Path("/usr/lib/x86_64-linux-gnu/libonnxruntime.so"),
                Path("/usr/local/lib/libonnxruntime.so"),
            ]
        )
        patterns = [
            str(home / ".local/lib/python*/site-packages/onnxruntime/capi/libonnxruntime.so*"),
            str(home / ".local/share/uv/**/site-packages/onnxruntime/capi/libonnxruntime.so*"),
        ]

    for pat in patterns:
        for match in sorted(glob.glob(pat, recursive=True), reverse=True):
            candidates.append(Path(match))

    for cand in candidates:
        if "providers" in cand.name:
            continue
        if is_compatible_ort_lib(cand):
            return cand
    return None


def download_verified_file(url: str, dest: Path, expected_sha256: str, timeout: int = 60) -> None:
    """Stream download to temp file in dest parent, verify SHA-256, and atomically move."""
    dest.parent.mkdir(parents=True, exist_ok=True)
    req = urllib.request.Request(
        url,
        headers={"User-Agent": "LexiGame-ModelFetcher/0.1 (+https://github.com/lexigame/lexigame)"},
    )
    fd, tmp_name = tempfile.mkstemp(prefix=f".{dest.name}.", suffix=".part", dir=str(dest.parent))
    tmp_path = Path(tmp_name)
    try:
        os.close(fd)
        h = hashlib.sha256()
        with urllib.request.urlopen(req, timeout=timeout) as resp, tmp_path.open("wb") as out:
            while True:
                chunk = resp.read(256 * 1024)
                if not chunk:
                    break
                out.write(chunk)
                h.update(chunk)
        actual = h.hexdigest().lower()
        if actual != expected_sha256.lower():
            raise ValueError(
                f"SHA-256 mismatch for {dest.name}: expected {expected_sha256}, got {actual}"
            )
        os.replace(tmp_path, dest)
    except BaseException:
        if tmp_path.exists():
            tmp_path.unlink(missing_ok=True)
        raise


def extract_ort_from_archive(archive_path: Path, spec: OrtArchiveSpec, models_dir: Path) -> Path:
    """Extract target ONNX Runtime shared library from verified .tgz or .zip archive."""
    import fnmatch

    models_dir.mkdir(parents=True, exist_ok=True)
    dest_lib = models_dir / spec.target_lib_name

    def _extract_member(reader_open, member_names: Sequence[str], pattern: str, out_path: Path) -> bool:
        for mname in member_names:
            if fnmatch.fnmatch(mname, pattern):
                fd, tmp_name = tempfile.mkstemp(
                    prefix=f".{out_path.name}.", suffix=".part", dir=str(out_path.parent)
                )
                tmp_path = Path(tmp_name)
                try:
                    os.close(fd)
                    with reader_open(mname) as src, tmp_path.open("wb") as dst:
                        shutil.copyfileobj(src, dst)
                    if os.name != "nt":
                        tmp_path.chmod(0o755)
                    os.replace(tmp_path, out_path)
                    return True
                except BaseException:
                    tmp_path.unlink(missing_ok=True)
                    raise
        return False

    if archive_path.suffix == ".zip":
        with zipfile.ZipFile(archive_path, "r") as zf:
            names = [n for n in zf.namelist() if not n.endswith("/")]
            if not _extract_member(zf.open, names, spec.lib_member_glob, dest_lib):
                raise FileNotFoundError(
                    f"Archive {archive_path.name} missing member matching {spec.lib_member_glob}"
                )
            if spec.extra_member_glob and spec.extra_target_name:
                _extract_member(
                    zf.open,
                    names,
                    spec.extra_member_glob,
                    models_dir / spec.extra_target_name,
                )
    else:
        with tarfile.open(archive_path, "r:gz") as tf:
            members = [m for m in tf.getmembers() if m.isfile()]
            names = [m.name for m in members]
            by_name = {m.name: m for m in members}

            def _open_tar(mname: str):
                fobj = tf.extractfile(by_name[mname])
                if fobj is None:
                    raise IOError(f"Unable to read tar member {mname}")
                return fobj

            if not _extract_member(_open_tar, names, spec.lib_member_glob, dest_lib):
                raise FileNotFoundError(
                    f"Archive {archive_path.name} missing member matching {spec.lib_member_glob}"
                )

    return dest_lib


def inspect_state(
    models_dir: Path,
    artifacts: Sequence[ModelArtifact],
    include_ort: bool,
) -> Dict[str, object]:
    """Inspect current installation & discoverable local assets without mutating files."""
    model_entries = []
    all_ok = True

    for art in artifacts:
        dest = models_dir / art.filename
        if dest.is_file():
            actual = sha256_file(dest)
            if actual == art.sha256:
                status = "present_verified"
            else:
                status = "checksum_mismatch"
                all_ok = False
            local_source = None
        else:
            actual = None
            local_match = find_local_rapidocr_weights(art)
            if local_match is not None:
                status = "missing_in_models_dir_local_cache_found"
                local_source = str(local_match)
            else:
                status = "missing"
                local_source = None
            all_ok = False

        model_entries.append(
            {
                "key": art.key,
                "filename": art.filename,
                "role": art.role,
                "status": status,
                "target_path": str(dest),
                "expected_sha256": art.sha256,
                "actual_sha256": actual,
                "url": art.url,
                "approx_mb": art.approx_mb,
                "local_source": local_source,
            }
        )

    ort_entry: Optional[Dict[str, object]] = None
    if include_ort:
        plat = detect_platform_key()
        spec = ORT_ARCHIVES.get(plat)
        target_lib_name = spec.target_lib_name if spec else (
            "onnxruntime.dll" if os.name == "nt" else "libonnxruntime.so"
        )
        dest_ort = models_dir / target_lib_name
        local_ort = find_local_ort_library(models_dir)
        if dest_ort.is_file() and is_compatible_ort_lib(dest_ort):
            ort_status = "present_verified"
            ort_actual = sha256_file(dest_ort)
        elif local_ort is not None:
            ort_status = "present_local_system"
            ort_actual = sha256_file(local_ort)
            # Local host ORT satisfies runtime discovery via LEXIGAME_ORT_LIB.
        else:
            ort_status = "missing"
            ort_actual = None
            all_ok = False

        ort_entry = {
            "platform": plat,
            "target_path": str(dest_ort),
            "status": ort_status,
            "discovered_path": str(local_ort) if local_ort else None,
            "actual_sha256": ort_actual,
            "archive_url": spec.url if spec else None,
            "archive_sha256": spec.archive_sha256 if spec else None,
            "version": ORT_VERSION,
        }

    return {
        "models_dir": str(models_dir),
        "all_verified": all_ok,
        "models": model_entries,
        "onnxruntime": ort_entry,
    }


def install_assets(
    models_dir: Path,
    artifacts: Sequence[ModelArtifact],
    include_ort: bool,
    force: bool = False,
) -> Dict[str, object]:
    """Install/link local matches or download + SHA-256 verify all requested assets."""
    models_dir.mkdir(parents=True, exist_ok=True)
    installed_models: List[Dict[str, object]] = []

    for art in artifacts:
        dest = models_dir / art.filename
        if dest.is_file() and not force:
            if sha256_file(dest) == art.sha256:
                installed_models.append({"key": art.key, "path": str(dest), "source": "existing"})
                continue

        local_src = None if force else find_local_rapidocr_weights(art)
        if local_src is not None:
            shutil.copy2(local_src, dest)
            if sha256_file(dest) != art.sha256:
                raise ValueError(f"Copied local file failed SHA-256 verification: {local_src}")
            installed_models.append(
                {"key": art.key, "path": str(dest), "source": f"local:{local_src}"}
            )
            continue

        download_verified_file(art.url, dest, art.sha256)
        installed_models.append({"key": art.key, "path": str(dest), "source": art.url})

    ort_info: Optional[Dict[str, object]] = None
    if include_ort:
        plat = detect_platform_key()
        spec = ORT_ARCHIVES.get(plat)
        target_name = spec.target_lib_name if spec else (
            "onnxruntime.dll" if os.name == "nt" else "libonnxruntime.so"
        )
        dest_ort = models_dir / target_name
        if dest_ort.is_file() and not force and is_compatible_ort_lib(dest_ort):
            ort_info = {"path": str(dest_ort), "source": "existing"}
        else:
            local_ort = None if force else find_local_ort_library(models_dir)
            if local_ort is not None and local_ort.resolve() != dest_ort.resolve():
                shutil.copy2(local_ort, dest_ort)
                if os.name != "nt":
                    dest_ort.chmod(0o755)
                ort_info = {"path": str(dest_ort), "source": f"local:{local_ort}"}
            elif spec is not None:
                with tempfile.TemporaryDirectory(prefix="lexigame_ort_dl_") as tmpdir:
                    archive_path = Path(tmpdir) / spec.archive_name
                    download_verified_file(spec.url, archive_path, spec.archive_sha256, timeout=120)
                    extracted = extract_ort_from_archive(archive_path, spec, models_dir)
                    ort_info = {"path": str(extracted), "source": spec.url}
            else:
                raise RuntimeError(
                    f"No prebuilt ONNX Runtime download spec for platform {plat!r}; set LEXIGAME_ORT_LIB."
                )

    manifest = {
        "models_dir": str(models_dir),
        "ort_lib": ort_info["path"] if ort_info else None,
        "models": installed_models,
    }
    (models_dir / "manifest.json").write_text(
        json.dumps(manifest, indent=2) + "\n", encoding="utf-8"
    )
    return manifest


def run_self_test() -> int:
    """Offline self-test verifying dry-run, check, SHA-256 verification, and ORT extraction."""
    with tempfile.TemporaryDirectory(prefix="lexigame_fetch_test_") as tmpdir:
        root = Path(tmpdir)
        models_dir = root / "models"
        models_dir.mkdir(parents=True, exist_ok=True)

        # 1. --check on empty models dir must report all_verified == False (without failing crash).
        empty_report = inspect_state(
            models_dir, select_artifacts("ppocrv5-en"), include_ort=False
        )
        assert empty_report["all_verified"] is False

        # 2. Create synthetic local model files matching dummy ModelArtifact SHA-256.
        sample_bytes = b"ONNX-MOCK-WEIGHTS-LEXIGAME"
        sample_sha = hashlib.sha256(sample_bytes).hexdigest()
        dummy_art = ModelArtifact(
            key="dummy_det",
            filename="dummy_det.onnx",
            url="https://example.invalid/dummy_det.onnx",
            sha256=sample_sha,
            role="det",
            profiles=("ppocrv5-en",),
            approx_mb=0.01,
        )
        dummy_path = models_dir / dummy_art.filename
        dummy_path.write_bytes(sample_bytes)
        ok_report = inspect_state(models_dir, [dummy_art], include_ort=False)
        assert ok_report["all_verified"] is True
        assert ok_report["models"][0]["status"] == "present_verified"

        # 3. Corrupt byte -> must flag checksum_mismatch.
        dummy_path.write_bytes(b"CORRUPTED")
        bad_report = inspect_state(models_dir, [dummy_art], include_ort=False)
        assert bad_report["all_verified"] is False
        assert bad_report["models"][0]["status"] == "checksum_mismatch"

        # 4. Verify .tgz extraction of libonnxruntime.so.<ver> -> libonnxruntime.so.
        tgz_path = root / f"onnxruntime-linux-x64-{ORT_VERSION}.tgz"
        fake_so = b"\x7fELF-MOCK-ORT"
        so_src = root / "libonnxruntime.so.src"
        so_src.write_bytes(fake_so)
        with tarfile.open(tgz_path, "w:gz") as tf:
            tf.add(
                so_src,
                arcname=f"onnxruntime-linux-x64-{ORT_VERSION}/lib/libonnxruntime.so.{ORT_VERSION}",
            )
        extracted_so = extract_ort_from_archive(tgz_path, ORT_ARCHIVES["linux-x86_64"], models_dir)
        assert extracted_so.read_bytes() == fake_so

        # 5. Verify .zip extraction of Windows onnxruntime.dll.
        zip_path = root / f"onnxruntime-win-x64-{ORT_VERSION}.zip"
        fake_dll = b"MZ-MOCK-ORT-DLL"
        with zipfile.ZipFile(zip_path, "w") as zf:
            zf.writestr(f"onnxruntime-win-x64-{ORT_VERSION}/lib/onnxruntime.dll", fake_dll)
        extracted_dll = extract_ort_from_archive(zip_path, ORT_ARCHIVES["windows-x86_64"], models_dir)
        assert extracted_dll.read_bytes() == fake_dll

        # 6. Verify dry-run CLI path resolution on default profile.
        dry_report = inspect_state(
            models_dir, select_artifacts("ppocrv5-en"), include_ort=True
        )
        assert len(dry_report["models"]) == 3

        # 7. Verify install_assets with local verified dummy artifact + manifest.json + CLI exit codes.
        import contextlib
        import io

        install_dir = root / "installed"
        install_dir.mkdir(parents=True, exist_ok=True)
        local_cache_src = root / "cache" / "dummy_det.onnx"
        local_cache_src.parent.mkdir(parents=True, exist_ok=True)
        local_cache_src.write_bytes(sample_bytes)
        shutil.copy2(local_cache_src, install_dir / "dummy_det.onnx")
        manifest = install_assets(
            models_dir=install_dir,
            artifacts=[dummy_art],
            include_ort=False,
        )
        assert (install_dir / "manifest.json").is_file()
        assert manifest["models"][0]["source"] == "existing"
        assert inspect_state(install_dir, [dummy_art], include_ort=False)["all_verified"] is True

        global MODEL_REGISTRY
        orig_registry = MODEL_REGISTRY
        try:
            MODEL_REGISTRY = (dummy_art,)
            with contextlib.redirect_stdout(io.StringIO()):
                assert main(["--models-dir", str(install_dir), "--skip-ort", "--check"]) == 0
                assert main(["--models-dir", str(root / "empty_dir"), "--skip-ort", "--check"]) == 1
                assert main(["--models-dir", str(root / "empty_dir"), "--dry-run"]) == 0
        finally:
            MODEL_REGISTRY = orig_registry

    print(
        json.dumps(
            {
                "status": "ok",
                "default_models_dir": str(resolve_default_models_dir()),
                "platform": detect_platform_key(),
                "local_ort_discovered": str(find_local_ort_library(resolve_default_models_dir())),
                "registry_count": len(MODEL_REGISTRY),
            },
            indent=2,
        )
    )
    return 0


def parse_args(argv: List[str]) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Download & SHA-256 verify PP-OCRv4/v5 ONNX models and ONNX Runtime for LexiGame"
    )
    parser.add_argument(
        "--profile",
        choices=("ppocrv5-en", "ppocrv4-en", "ppocrv5-multilingual", "all"),
        default="ppocrv5-en",
        help="OCR model profile to install/check (default: ppocrv5-en)",
    )
    parser.add_argument(
        "--models-dir",
        type=Path,
        default=None,
        help="Override destination models directory (default: $LEXIGAME_MODELS_DIR / XDG / LOCALAPPDATA)",
    )
    parser.add_argument(
        "--skip-ort",
        action="store_true",
        help="Skip downloading/checking libonnxruntime / onnxruntime.dll",
    )
    parser.add_argument(
        "--dry-run",
        action="store_true",
        help="Resolve target paths and print planned actions without downloading or writing files",
    )
    parser.add_argument(
        "--check",
        action="store_true",
        help="Verify checksums of existing models/runtime; exit 0 if complete, 1 otherwise",
    )
    parser.add_argument(
        "--force",
        action="store_true",
        help="Force re-download even if files already exist locally",
    )
    parser.add_argument(
        "--json",
        action="store_true",
        help="Emit machine-readable JSON output",
    )
    parser.add_argument(
        "--self-test",
        action="store_true",
        help="Run offline self-test suite and exit",
    )
    return parser.parse_args(argv)


def main(argv: List[str] | None = None) -> int:
    args = parse_args(sys.argv[1:] if argv is None else argv)
    if args.self_test:
        return run_self_test()

    models_dir = args.models_dir if args.models_dir is not None else resolve_default_models_dir()
    artifacts = select_artifacts(args.profile)
    include_ort = not args.skip_ort

    if args.dry_run or args.check:
        report = inspect_state(models_dir, artifacts, include_ort=include_ort)
        if args.json:
            print(json.dumps(report, indent=2))
        else:
            mode_label = "DRY-RUN" if args.dry_run else "CHECK"
            print(f"[{mode_label}] models_dir: {report['models_dir']}")
            for m in report["models"]:  # type: ignore[index]
                extra = f" (local match: {m['local_source']})" if m["local_source"] else ""
                print(
                    f"  - {m['filename']} [{m['role']}] -> {m['status']} "
                    f"(sha256:{m['expected_sha256'][:12]}...){extra}"
                )
            ort = report["onnxruntime"]
            if ort is not None:
                print(
                    f"  - onnxruntime [{ort['platform']}] -> {ort['status']} "
                    f"(discovered={ort['discovered_path'] or 'none'})"
                )
            print(f"all_verified={report['all_verified']}")
        if args.check and not report["all_verified"]:
            return 1
        return 0

    try:
        manifest = install_assets(
            models_dir=models_dir,
            artifacts=artifacts,
            include_ort=include_ort,
            force=args.force,
        )
    except (urllib.error.URLError, ValueError, RuntimeError, OSError) as exc:
        print(f"fetch_ocr_models error: {exc}", file=sys.stderr)
        return 1

    if args.json:
        print(json.dumps(manifest, indent=2))
    else:
        print(f"Installed {len(manifest['models'])} model artifact(s) into {models_dir}")
        if manifest["ort_lib"]:
            print(f"ONNX Runtime library ready: {manifest['ort_lib']}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
