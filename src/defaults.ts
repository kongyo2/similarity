export const ANALYZER_MODES = ["functions", "types", "classes", "overlap"] as const;
export const TYPE_FILTERS = ["all", "interface", "type"] as const;

export const DEFAULT_MODES: readonly (typeof ANALYZER_MODES)[number][] = ANALYZER_MODES;
export const DEFAULT_EXTENSIONS = ["ts", "tsx", "mts", "cts"];
export const DEFAULT_EXCLUDES = ["node_modules/", "dist/", "coverage/"];
export const DEFAULT_THRESHOLD = 0.8;
export const DEFAULT_MIN_LINES = 3;
export const DEFAULT_OVERLAP_MIN_WINDOW = 8;
export const DEFAULT_OVERLAP_MAX_WINDOW = 30;
export const MAX_OVERLAP_WINDOW = 1000;
export const DEFAULT_OVERLAP_SIZE_TOLERANCE = 0.2;
