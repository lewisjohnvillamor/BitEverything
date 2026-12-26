// The files on the download page. `stable` is the release asset name from
// .github/workflows/release.yml (docs/releasing.md): with PUBLIC_RELEASED=1 each
// button links to /releases/latest/download/<stable>; before that, to the builds page.
// `artifact` is the Desktop builds artifact that holds the files for that system.

export interface DownloadFile {
  /** What the button says after "Download", such as "x64". */
  label: string;
  stable: string;
}

export interface DownloadRow {
  name: string;
  type: string;
  text: string;
  files: DownloadFile[];
}

export const WINDOWS: DownloadRow[] = [
  {
    name: "Installer",
    type: ".exe",
    text: "Per-user setup, with the `bite` command.",
    files: [
      { label: "x64", stable: "BitEverything-windows-x64-setup.exe" },
      { label: "ARM64", stable: "BitEverything-windows-arm64-setup.exe" },
    ],
  },
  {
    name: "Portable",
    type: ".zip",
    text: "Extract and run BitEverything.exe.",
    files: [
      { label: "x64", stable: "BitEverything-windows-x64.zip" },
      { label: "ARM64", stable: "BitEverything-windows-arm64.zip" },
    ],
  },
];

export const LINUX: DownloadRow[] = [
  {
    name: "AppImage",
    type: ".AppImage",
    text: "Runs without installing. Make it executable first.",
    files: [
      { label: "x64", stable: "BitEverything-linux-x86_64.AppImage" },
      { label: "ARM64", stable: "BitEverything-linux-aarch64.AppImage" },
    ],
  },
  {
    name: "Debian, Ubuntu",
    type: ".deb",
    text: "Ubuntu 20.04 and later, Debian 11 and later.",
    files: [
      { label: "x64", stable: "BitEverything-linux-amd64.deb" },
      { label: "ARM64", stable: "BitEverything-linux-arm64.deb" },
    ],
  },
  {
    name: "Fedora, openSUSE",
    type: ".rpm",
    text: "Tested on Fedora.",
    files: [
      { label: "x64", stable: "BitEverything-linux-x86_64.rpm" },
      { label: "ARM64", stable: "BitEverything-linux-aarch64.rpm" },
    ],
  },
  {
    name: "Tarball",
    type: ".tar.gz",
    text: "Extract and run `bin/biteverything`.",
    files: [
      { label: "x64", stable: "BitEverything-linux-amd64.tar.gz" },
      { label: "ARM64", stable: "BitEverything-linux-arm64.tar.gz" },
    ],
  },
];

export const MAC: DownloadRow[] = [
  {
    name: "Apple silicon",
    type: ".dmg",
    text: "M1 and later.",
    files: [{ label: "Apple silicon", stable: "BitEverything-macos-arm64.dmg" }],
  },
  {
    name: "Intel",
    type: ".dmg",
    text: "Intel Macs.",
    files: [{ label: "Intel", stable: "BitEverything-macos-x64.dmg" }],
  },
];

/** Artifact names in the Desktop builds workflow (BitEverything-<runner.os>-<arch>). */
export const ARTIFACTS = {
  windows: "BitEverything-Windows-X64 or -ARM64",
  linux: "BitEverything-Linux-X64 or -ARM64",
  mac: "BitEverything-macOS-ARM64 or -X64",
};
