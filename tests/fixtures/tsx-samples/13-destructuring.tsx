const obj = { a: 1, b: { c: 2 }, d: 3 };
const { a, b: { c }, ...rest } = obj;
const [x, , z = 9] = [10, 20];
export const result = [a, c, rest.d, x, z];
