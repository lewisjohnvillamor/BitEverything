import { getImage } from "astro:assets";
import search from "@/assets/screens/1-search-light.png";
import filtersDark from "@/assets/screens/2-filters-dark.png";
import inside from "@/assets/screens/3-inside-files-light.png";
import patternDark from "@/assets/screens/4-pattern-dark.png";
import settings from "@/assets/screens/5-settings-light.png";
import usage from "@/assets/screens/6-disk-usage-light.png";

export const SHOTS = {
  search: {
    src: search,
    alt: "BitEverything on Windows 11 in light mode: typing “invoice” lists 50 matching PDF files with their folders, dates and sizes.",
    caption: "Results as you type",
  },
  filtersDark: {
    src: filtersDark,
    alt: "BitEverything in dark mode: the search “report ext:pdf” narrows the results to four quarterly report PDFs.",
    caption: "Filters: report ext:pdf finds the quarterly reports",
  },
  inside: {
    src: inside,
    alt: "BitEverything searching inside files: “content:revenue ext:txt” finds four text summaries that contain the word revenue.",
    caption: "content:revenue finds text inside files",
  },
  patternDark: {
    src: patternDark,
    alt: "BitEverything in dark mode with a regex: search for photo names IMG_4100 to IMG_4149, showing 100 JPG results.",
    caption: "regex: matches exact name patterns",
  },
  settings: {
    src: settings,
    alt: "BitEverything settings: appearance, launch at sign-in, the Ctrl+Shift+Space global shortcut, keeping the index between launches, the Use less memory option and hidden files.",
    caption: "Settings, including the Use less memory option",
  },
  usage: {
    src: usage,
    alt: "Disk usage in BitEverything: a map of 1.1 GB in five folders, with larger blocks for larger folders, coloured by kind of file, beside a list of the biggest files.",
    caption: "Disk usage: larger blocks take more space",
  },
};

/** Absolute WebP URLs of the screenshots, for JSON-LD. */
export async function screenshotUrls(siteUrl: string): Promise<string[]> {
  const out: string[] = [];
  for (const shot of Object.values(SHOTS)) {
    const img = await getImage({ src: shot.src, width: 1600, format: "webp" });
    out.push(new URL(img.src, siteUrl + "/").toString());
  }
  return out;
}
