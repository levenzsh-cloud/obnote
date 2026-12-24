const config = { theme: "dark", size: 14 } satisfies Record<string, string | number>;
const maybe: string | null = "值";
export const result = [config.theme, (maybe as string).length, maybe!.length];
