const map = new Map<string, number>([["a", 1], ["b", 2]]);
const set = new Set([1, 2, 2, 3]);
export const result = [map.get("b"), set.size];
