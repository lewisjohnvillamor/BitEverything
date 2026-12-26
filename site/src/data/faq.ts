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
    a: "Windows 10 and 11 (installer or portable ZIP) and Linux (AppImage, .deb, .rpm or tarball), both on x64 and ARM64. The Windows version for ARM64 is new and was tested automatically, but not yet on a real ARM laptop. macOS on Apple silicon and Intel is a preview, not yet notarized by Apple. Windows users can also get it from the Microsoft Store.",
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
    a: "Yes, when you ask. A content: term reads files under 64 MiB that match the rest of the search: plain text and code, PDF, Word, Excel, PowerPoint, OpenDocument and saved mail among them. The Inside files switch in the footer, off at first, has plain words looked for in documents, text and code too. Nothing read there is kept. Narrowing with ext: or path: keeps it fast.",
  },
  {
    q: "Can it find words in screenshots and photos?",
    a: "Yes, if you turn on Read words in pictures in Settings and pick the folders. It is off at first. Each picture is read once, on your computer, with the text recognition of Windows or macOS, or with tesseract on Linux. The words are saved on your computer in a file that is not encrypted, and Forget deletes them.",
  },
  {
    q: "Does it remember what I searched for?",
    a: "Your last 5 searches, so that you can go back to them from the empty search box. They are in a file on your computer that is not encrypted, without what was found or when. Take one off, clear them all, or turn Recent searches off in Settings, which deletes the file.",
  },
  {
    q: "Can it show a file without opening it?",
    a: "Yes, select it and press Space. On Windows and Linux, photos show as pictures, and PDF, Word, Excel and other documents as the text in them, without their layout. Windows shows the kinds of picture it can read itself, Linux JPEG, PNG and BMP. A Mac uses Quick Look.",
  },
  {
    q: "Can it find duplicate files?",
    a: "Yes, in the free app. Open Disk usage and choose Find duplicates. Files are compared byte for byte, those of 1 MB or more at first. Nothing is selected for you, moving copies to the trash asks first, and one of each always stays.",
  },
  {
    q: "What does it need from my computer?",
    a: "On Windows, administrator rights are optional: they let the first index of a whole drive read the NTFS file table. On Linux it needs glibc 2.30 or later and OpenGL; on very large folder trees it uses at most half of the inotify watch limit and checks the rest every minute, and the footer shows a command to raise the limit. On a Mac, Full Disk Access is optional, only to search protected folders. For very large collections, low-memory mode (Use less memory in Settings) keeps the index in a mapped file instead of memory.",
  },
];

export const PRO_FAQ: Faq[] = [
  {
    q: "What does BitEverything Pro do?",
    a: "Pro is a separate program, biteverything-mcp, that gives desktop AI apps a fast view of your files through the Model Context Protocol (MCP): folder maps, folder summaries, search by name, recent changes and, if you allow it, document reading and reorganizing plans. Assistants only see the folders you allow.",
  },
  {
    q: "Which AI apps work with Pro?",
    a: "Claude Desktop, Claude Code, Cursor, VS Code, Codex, Cline, LM Studio and other apps that support MCP on the same computer. Web and phone chat apps cannot connect to it.",
  },
  {
    q: "Which AI models work with Pro?",
    a: "Any model the app uses. Pro runs no model itself. Cline, for example, can use OpenRouter, Anthropic, OpenAI, Gemini or a local model, and LM Studio runs models on your computer. Pro keeps its answers within a token budget, so small local models can use them. What the assistant receives goes to whichever company runs its model; with a local model, nothing leaves your computer.",
  },
  {
    q: "What can an assistant read?",
    a: "By default, only file names, sizes and dates in the folders you allow. If you turn reading on for an assistant, it can read Word, Excel and PowerPoint files, CSV and TSV, the text of PDFs, and text and code files, as Markdown. For photos, video and audio it gets details only: size, length, date taken and whether there is location data, never the coordinates. Scanned PDFs without text, old .doc, .xls and .ppt files and files that need a password are not read.",
  },
  {
    q: "Can an assistant change my files?",
    a: "Not by itself. Reorganizing is off by default. If you turn it on for an assistant, it can draft a plan of new folders, moves and renames. Nothing changes until you run biteverything-mcp plan apply in a terminal, and plan undo puts the files back. A plan cannot delete anything.",
  },
  {
    q: "Does Pro send my files anywhere?",
    a: "Pro itself sends no file names or contents to the publisher or anyone else, and logs every call on your computer without file contents. What the assistant receives goes to whichever company runs its model, under that company's policy. With a local model, nothing leaves your computer. Online activation sends only the license and a random device identifier to the licensing service, to count devices.",
  },
  {
    q: "How is it different from a filesystem connector?",
    a: "Pro answers from an index in one call within a token budget. On 1,000,000 files, an overview of every folder took Pro 1 call, 95 ms and about 4,000 tokens. The reference filesystem MCP server (version 2.5.0), which Claude Desktop's Filesystem connector is built on (the bundled version may differ), stopped with an error at 100,000 entries; split by top folder it took 100 calls, 102 s and about 30 million tokens. Pro returns exact totals and the top matches, not every path. Measured on one Linux machine with the folders cached.",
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
    a: "No, Pro can index the allowed folders itself. When the free app is running, Pro uses its live index, so answers come from the same up-to-date index you search yourself.",
  },
  {
    q: "How do I keep my license key out of shell history?",
    a: "Save the key in a file and run biteverything-mcp activate license.txt, or pipe it to biteverything-mcp activate -.",
  },
  {
    q: "I lost my license key. How do I get it back?",
    a: "Enter the email address you bought with on the recover page and, if a purchase matches, the key is emailed to that address.",
  },
];
