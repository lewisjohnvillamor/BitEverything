// The site's own icon set, drawn here (DESIGN.md, Icons and images): 24px grid, 1.75px stroke,
// round caps and joins, currentColor, no fills except tiny dots. Rendered by components/Icon.astro.
export const ICON_PATHS = {
  search: `<circle cx="10.5" cy="10.5" r="6.5"/><path d="M15.25 15.25 20 20"/>`,
  folder: `<path d="M3.5 7.5a2 2 0 0 1 2-2h3.7a2 2 0 0 1 1.4.6l1.4 1.4h6.5a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2z"/>`,
  drive: `<path d="M4.5 13.5 7 6.6A2 2 0 0 1 8.9 5.3h6.2a2 2 0 0 1 1.9 1.3l2.5 6.9"/><rect x="3.5" y="13.5" width="17" height="6" rx="2"/><circle cx="16.5" cy="16.5" r="1" fill="currentColor" stroke="none"/>`,
  filter: `<path d="M4 5h16l-6.25 7.5v5.25L10.25 19.5v-7z"/>`,
  regex: `<path d="M7 4.5H5.5v15H7M17 4.5h1.5v15H17M12 8.5v7M9 10.25l6 3.5M15 10.25l-6 3.5"/>`,
  document: `<path d="M13.5 3.5H7a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V9z"/><path d="M13.5 3.5V9H19M8.5 13h7M8.5 16.5h4.5"/>`,
  clock: `<circle cx="12" cy="12" r="8.5"/><path d="M12 7.5V12l3 2"/>`,
  keyboard: `<rect x="2.5" y="6" width="19" height="12" rx="2"/><path d="M6.5 10h.01M10 10h.01M14 10h.01M17.5 10h.01M7.5 14h9"/>`,
  terminal: `<rect x="3" y="4.5" width="18" height="15" rx="2"/><path d="m7 9.5 3 2.5-3 2.5M12.5 15h4.5"/>`,
  lock: `<rect x="5" y="10.5" width="14" height="10" rx="2"/><path d="M8 10.5V7.5a4 4 0 0 1 8 0v3M12 14.5v2"/>`,
  offline: `<path d="M5 12.25a9.75 9.75 0 0 1 4.4-2.4M14.2 9.7a9.75 9.75 0 0 1 4.8 2.55M8.6 15.75a5 5 0 0 1 5.3-1M4 4l16 16"/><circle cx="12" cy="19.25" r="1" fill="currentColor" stroke="none"/>`,
  shield: `<path d="M12 3.5 19 6v5.5c0 4.5-3 7.6-7 9-4-1.4-7-4.5-7-9V6z"/><path d="m9 12 2 2 4-4"/>`,
  feather: `<path d="M7 17C7 9.5 11.5 4.5 19.5 4.5 19.5 12.5 14.5 17 7 17z"/><path d="M4.5 19.5 14 10"/>`,
  gauge: `<path d="M4.6 17.5a8.5 8.5 0 1 1 14.8 0"/><path d="M12 14l3.75-4.25"/><circle cx="12" cy="14" r="1" fill="currentColor" stroke="none"/>`,
  chip: `<rect x="6.5" y="6.5" width="11" height="11" rx="1.5"/><path d="M9.5 3.5v3M14.5 3.5v3M9.5 17.5v3M14.5 17.5v3M3.5 9.5h3M3.5 14.5h3M17.5 9.5h3M17.5 14.5h3"/>`,
  download: `<path d="M12 4v11M7.5 10.5 12 15l4.5-4.5M5 19.5h14"/>`,
  check: `<path d="m5 12.5 4.5 4.5L19 7.5"/>`,
  monitor: `<rect x="3" y="4.5" width="18" height="12" rx="2"/><path d="M12 16.5v3.5M8.5 20h7"/>`,
  laptop: `<rect x="5" y="5.5" width="14" height="10" rx="1.5"/><path d="M2.5 18.5h19"/>`,
  restart: `<path d="M19.5 12a7.5 7.5 0 1 1-2.2-5.3"/><path d="M19.5 4.5v4h-4"/>`,
  play: `<path d="M8 5.5v13l10.5-6.5z"/>`,
  pause: `<path d="M9 5.5v13M15 5.5v13"/>`,
} as const;

export type IconName = keyof typeof ICON_PATHS;
export const ICON_NAMES = Object.keys(ICON_PATHS) as IconName[];

