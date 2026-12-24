function first<item>(xs: item[]): item { return xs[0]; }
export const result = first<string>(["甲", "乙"]);
