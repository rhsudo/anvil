/** The page that shows most of itself, of `count` pages `width` wide, in a box scrolled `left`. An iPhone scrolls past either end and back. */
export const pageAt = (left: number, width: number, count: number) => (width > 0 ? Math.min(Math.max(Math.round(left / width), 0), count - 1) : 0);
