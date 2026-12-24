function fmt(x: string): string;
function fmt(x: number): string;
function fmt(x: any): string { return String(x); }
export const result = fmt(42);
