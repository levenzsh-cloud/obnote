class Box<value> { constructor(public v: value) {} }
const box = new Box<number>(9);
export const result = box.v;
