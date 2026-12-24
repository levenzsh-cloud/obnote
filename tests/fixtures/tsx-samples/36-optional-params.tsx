function greet(name?: string, punct: string = "!"): string { return (name ?? "朋友") + punct; }
export const result = [greet(), greet("赵")];
