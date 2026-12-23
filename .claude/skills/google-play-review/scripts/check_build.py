#!/usr/bin/env python3
"""Look for Google Play problems in an Android build. Standard library only.

    check_build.py --project DIR [--artifact FILE.aab|FILE.apk]

Reads only. Prints leads to confirm, and exits with 1 if any is a BLOCKER.
"""
import argparse
import re
import struct
import sys
import xml.etree.ElementTree as ET
import zipfile
from pathlib import Path

A = "{http://schemas.android.com/apk/res/android}"
TOOLS = "{http://schemas.android.com/tools}"
TARGET, NEXT_DATE = 36, "1 February 2027"
DECLARE = {
    "MANAGE_EXTERNAL_STORAGE": "all files access: declaration, and only for listed core purposes",
    "READ_MEDIA_IMAGES": "photo access: declaration, or use the photo picker",
    "READ_MEDIA_VIDEO": "video access: declaration, or use the photo picker",
    "QUERY_ALL_PACKAGES": "sees every installed app: declaration, or use <queries>",
    "REQUEST_INSTALL_PACKAGES": "installs packages: only as a core feature",
    "ACCESS_BACKGROUND_LOCATION": "background location: declaration",
    "USE_EXACT_ALARM": "exact alarms: only alarm, timer and calendar apps",
    "USE_FULL_SCREEN_INTENT": "full-screen notifications: alarms and calls",
    "BODY_SENSORS": "body sensors: health uses only, granular ones from target 36",
    "AD_ID": "advertising ID: only if it is used, never in apps for children only",
}
DEFAULT_APP = re.compile(r"(READ|SEND|WRITE|RECEIVE)_(SMS|MMS|WAP_PUSH)$|_CALL_LOG$|PROCESS_OUTGOING_CALLS$")
found = []


def say(level, text):
    found.append(level)
    print(f"{level:8} {text}")


def manifest(project):
    """The merged release manifest if there is one, or else the source."""
    merged = [p for p in project.glob("**/intermediates/merged_manifest*/**/AndroidManifest.xml")
              if "release" in str(p).lower()]
    if merged:
        return max(merged, key=lambda p: p.stat().st_mtime), True
    own = [p for p in project.glob("**/src/main/AndroidManifest.xml") if "node_modules" not in p.parts]
    own.sort(key=lambda p: ("app" not in p.parts, len(p.parts)))
    return (own[0], False) if own else (None, False)


def check_manifest(path, merged):
    print(f"\nManifest: {path}")
    if not merged:
        say("CHECK", "not the merged manifest: build a release first, libraries may add permissions")
    root = ET.parse(path).getroot()
    app = root.find("application")
    asked = {p.get(A + "name", ""): p for tag in ("uses-permission", "uses-permission-sdk-23")
             for p in root.findall(tag) if p.get(TOOLS + "node") != "remove"}
    for name, tag in sorted(asked.items()):
        limit = f" (up to API {tag.get(A + 'maxSdkVersion')})" if tag.get(A + "maxSdkVersion") else ""
        short = name.rsplit(".", 1)[-1]
        if DEFAULT_APP.search(short):
            say("RISK", f"{short}{limit}: only for the default SMS, phone or assistant app")
        elif short in DECLARE:
            say("RISK", f"{short}{limit}: {DECLARE[short]}")
        else:
            print(f"         {name}{limit}")
    if merged and "android.permission.INTERNET" not in asked:
        say("OK", "no INTERNET permission: the app cannot open a connection itself")
    sdk = root.find("uses-sdk")
    target = sdk.get(A + "targetSdkVersion") if sdk is not None else None
    if target and target.isdigit():
        good = int(target) >= TARGET
        say("OK" if good else "BLOCKER", f"targets API {target}; phones need {TARGET} (Wear OS and cars 35, TV and XR 34)")
    else:
        say("CHECK", f"target API not in this manifest; phones need {TARGET}")
    if app is None:
        return
    for flag in ("debuggable", "testOnly"):
        if app.get(A + flag) == "true":
            say("BLOCKER", f"android:{flag} is on")
    if app.get(A + "usesCleartextTraffic") == "true":
        say("RISK", "cleartext traffic is allowed: personal data must go over HTTPS")
    for service in app.findall("service"):
        name, kind = service.get(A + "name"), service.get(A + "foregroundServiceType")
        if kind:
            say("RISK", f"foreground service {name} ({kind}): declaration with a video")
        guard = service.get(A + "permission", "")
        if guard.endswith("BIND_ACCESSIBILITY_SERVICE"):
            say("RISK", f"accessibility service {name}: declaration, disclosure and consent")
        if guard.endswith("BIND_VPN_SERVICE"):
            say("RISK", f"VPN service {name}: organisation account and declaration")


def alignment(data):
    """The smallest alignment of an ELF file's LOAD segments."""
    if data[:4] != b"\x7fELF":
        return None
    wide, order = data[4] == 2, "<" if data[5] == 1 else ">"
    at = struct.unpack_from(order + ("Q" if wide else "I"), data, 32 if wide else 28)[0]
    size, count = struct.unpack_from(order + "HH", data, 54 if wide else 42)
    aligns = []
    for n in range(count):
        start = at + n * size
        if struct.unpack_from(order + "I", data, start)[0] == 1:
            aligns.append(struct.unpack_from(order + ("Q" if wide else "I"), data, start + (48 if wide else 28))[0])
    return min(aligns, default=None)


def check_artifact(path):
    print(f"\nBuild: {path}")
    if path.suffix != ".aab":
        say("CHECK", "not an app bundle: Play wants an .aab for new apps")
    with zipfile.ZipFile(path) as build:
        names = build.namelist()
        dex = sum(i.file_size for i in build.infolist() if i.filename.endswith(".dex"))
        big = dex > 10_000_000
        say("RISK" if big else "OK", f"{dex / 1e6:.1f} MB of DEX" + (": over 10 MB needs 25% optimised by 15 February 2027" if big else ""))
        abis = {}
        for name in names:
            m = re.search(r"(?:^|/)lib/([^/]+)/([^/]+\.so)$", name)
            if m and "BUNDLE-METADATA" not in name:
                abis.setdefault(m[1], {})[m[2]] = name
        every = set().union(*abis.values()) if abis else set()
        for abi, libs in sorted(abis.items()):
            lacks = sorted(every - set(libs))
            if lacks:
                say("BLOCKER", f"{abi} has no {', '.join(lacks)}: the app crashes there if it loads it")
            if abi in ("arm64-v8a", "x86_64"):
                small = [so for so, name in libs.items() if (alignment(build.read(name)) or 0x4000) < 0x4000]
                if small:
                    say("BLOCKER", f"{abi}: no 16 KB pages in {', '.join(sorted(small))} (updates refused from {NEXT_DATE})")
                else:
                    say("OK", f"{abi}: {len(libs)} libraries, all ready for 16 KB pages")
        if {"armeabi-v7a", "x86"} & set(abis) and not {"arm64-v8a", "x86_64"} & set(abis):
            say("BLOCKER", "native code is 32-bit only")


SKIP = {"build", "node_modules", ".git", ".gradle", "Pods", "ios", "target", "test", "androidTest", "tests"}
CODE = {".kt", ".java", ".xml", ".js", ".jsx", ".ts", ".tsx", ".dart"}


def check_sources(project):
    print(f"\nSources: {project}")
    policy, leads = [], {}
    looks = {
        "loads code at run time": r"\b(Dex|Path|InMemoryDex)ClassLoader\s*\(",
        "WebView with a JavaScript interface": r"addJavascriptInterface\s*\(",
        "possible secret": r"sk_live_\w{8}|AKIA[0-9A-Z]{16}|-----BEGIN (RSA |EC )?PRIVATE KEY",
        "pays outside Play Billing? fine for physical goods": r"checkout\.stripe\.com|paypal\.com/|buy\.stripe\.com",
        "makes accounts: check deletion in the app and on the web": r"createUserWithEmailAndPassword|createAccount\s*\(|signUp\s*\(",
    }
    for path in sorted(project.rglob("*")):
        inside = path.relative_to(project)
        if path.suffix not in CODE or SKIP & set(inside.parts) or not path.is_file():
            continue
        for number, line in enumerate(path.read_text(errors="ignore").splitlines(), 1):
            if re.search(r"privacy[ _-]?policy", line, re.I):
                policy.append(f"{inside}:{number}")
            for what, look in looks.items():
                if re.search(look, line):
                    leads.setdefault(what, []).append(f"{inside}:{number}")
    if policy:
        say("CHECK", f"privacy policy mentioned at {policy[0]}: make sure people can reach it")
    else:
        say("BLOCKER", "no privacy policy found in the app: every app needs a link or its text inside")
    for what, places in leads.items():
        say("RISK", f"{what}: {', '.join(places[:5])}")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--project", type=Path, help="folder of the Android project")
    parser.add_argument("--artifact", type=Path, help="the release .aab, or an .apk")
    args = parser.parse_args()
    if not args.project and not args.artifact:
        parser.error("give --project, --artifact or both")
    if args.project:
        if not args.project.is_dir():
            parser.error(f"no folder {args.project}")
        path, merged = manifest(args.project)
        if path:
            check_manifest(path, merged)
        else:
            say("CHECK", "no AndroidManifest.xml found")
        check_sources(args.project)
    if args.artifact:
        if not args.artifact.is_file() or not zipfile.is_zipfile(args.artifact):
            parser.error(f"not a bundle or APK: {args.artifact}")
        check_artifact(args.artifact)
    print("\n" + ", ".join(f"{found.count(k)} {k}" for k in ("BLOCKER", "RISK", "CHECK", "OK")))
    print("The Play Console forms cannot be seen from here.")
    return int("BLOCKER" in found)


if __name__ == "__main__":
    sys.exit(main())
