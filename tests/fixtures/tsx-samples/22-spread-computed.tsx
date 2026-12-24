const key: string = "动态";
const base = { a: 1, [key]: 2 };
export const result = { ...base, b: 3 };
