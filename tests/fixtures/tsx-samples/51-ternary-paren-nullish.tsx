const maybe: string | null = null;
const nested = true ? (false ? "x" : maybe ?? "兜底") : "y";
const plain = true ? (1 + 2) : 0;
const viaOps = true ? maybe ?? (plain) : 0;
export const result = [nested, plain, viaOps];
