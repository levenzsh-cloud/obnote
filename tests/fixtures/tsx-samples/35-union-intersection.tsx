type A = { x: number };
type B = { y: string };
const both: A & B = { x: 1, y: "二" };
const either: string | number = 7;
export const result = [both.x, both.y, either];
