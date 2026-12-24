function identity<T>(x: T): T { return x; }
export const result = identity<string>("ok");
