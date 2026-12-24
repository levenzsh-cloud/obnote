interface Item { name: string; score: number }
const items: Item[] = [{ name: "甲", score: 3 }, { name: "乙", score: 9 }, { name: "丙", score: 5 }];
export const result = items.filter((i) => i.score > 4).map((i) => i.name).join(",");
