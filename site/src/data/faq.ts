export interface Faq {
  q: string;
  a: string;
}

export const HOME_FAQ: Faq[] = [
  {
    q: "What is BitEverything?",
    a: "BitEverything is a free, open-source (MIT) app that finds files and folders by name. Results appear as you type, across every drive on your computer. It is written in Rust with the egui interface library and published by Lewis Software Solutions.",
  },
  {
    q: "Is BitEverything free?",
    a: "Yes. The app, the quick search window and the bite command-line tool are free and MIT licensed, with no account. BitEverything Pro is a separate paid program for connecting AI assistants; you do not need it to search.",
  },
  {
    q: "Which operating systems does it run on?",
    a: "Windows 10 and 11 (installer or portable ZIP) and Linux on x64 and ARM64 (AppImage, .deb, .rpm or tarball). macOS on Apple silicon and Intel is a preview, not yet notarized by Apple. Windows users can also get it from the Microsoft Store.",
  },
  {
    q: "How does it index a whole drive so fast?",
    a: "On Windows, started as administrator, it reads the NTFS file table directly for the first index of a whole drive, then follows the NTFS change journal so a relaunch does not rescan: on one measured Windows runner with 2.46 million files and folders, a relaunch had a complete index in 0.61 s. Without administrator rights it walks the folders instead.",
  },
  {
    q: "Does BitEverything send any data?",
    a: "No. It has no account, analytics or telemetry and makes no internet connections. The index stays on your computer. The app listens only on 127.0.0.1, so the bite tool and Pro can search its index.",
  },
  {
    q: "Can it search inside files?",
    a: "Yes, when you ask. A content: term reads regular files under 64 MiB that match the rest of the search, in UTF-8 or UTF-16, matching accented letters in any case. Otherwise it reads only names, sizes and dates. Narrowing with ext: or path: keeps it fast.",
  },
  {
    q: "What does it need from my computer?",
    a: "On Windows, administrator rights are optional: they let the first index of a whole drive read the NTFS file table. On Linux it needs glibc 2.30 or later and OpenGL; on very large folder trees it uses at most half of the inotify watch limit and checks the rest every minute, and the footer shows a command to raise the limit. On a Mac, Full Disk Access is optional, only to search protected folders. For very large collections, low-memory mode (Use less memory in Settings) keeps the index in a mapped file instead of memory.",
  },
];

export const PRO_FAQ: Faq[] = [
  {
    q: "What does BitEverything Pro do?",
    a: "Pro is a separate program, biteverything-mcp, that lets AI assistants search files on your PC by name through the Model Context Protocol (MCP). Assistants only see the folders you allow.",
  },
  {
    q: "Which AI assistants work with Pro?",
    a: "Claude Desktop, Claude Code, Cursor, VS Code, Codex and other clients that support the Model Context Protocol.",
  },
  {
    q: "Can an assistant read my files?",
    a: "Only if you allow it. By default Pro answers with file names and paths in the folders you allow. Reading text files is an option you turn on yourself.",
  },
  {
    q: "Does Pro send my files anywhere?",
    a: "Pro itself sends no file names or contents to the publisher. It logs every call locally, without file contents. Online activation sends only the license and a random device identifier to the licensing service, to count devices. What an assistant does with results is governed by that assistant's own policy.",
  },
  {
    q: "Is it a subscription?",
    a: "No. Pro is a one-time payment: Personal $29 (1 user, 3 devices), Professional $59 (1 user, 10 devices) or Team $119 (5 users, 20 devices), in US dollars.",
  },
  {
    q: "Does it work offline?",
    a: "Yes, after activation. The license key is Ed25519-signed and verified on your computer.",
  },
  {
    q: "Do I need the free app for Pro?",
    a: "Pro is a separate program. When the free app is running, Pro uses its live index, so answers come from the same up-to-date index you search yourself.",
  },
  {
    q: "I lost my license key. How do I get it back?",
    a: "Enter the email address you bought with on the recover page and, if a purchase matches, the key is emailed to that address.",
  },
];
