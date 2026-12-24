declare function pick<item>(xs: item[]): item;
const pickImpl = (xs: any[]) => xs[0];
export const result = pickImpl([7, 8]);
