abstract class Shape { abstract area(): number; describe(): string { return `面积 ${this.area()}`; } }
class Square extends Shape { constructor(private side: number) { super(); } area(): number { return this.side * this.side; } }
export const result = new Square(3).describe();
