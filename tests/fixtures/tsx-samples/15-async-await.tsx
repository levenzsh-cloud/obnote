async function load(): Promise<number> { return 20; }
export const result = (async () => (await load()) + 22)();
