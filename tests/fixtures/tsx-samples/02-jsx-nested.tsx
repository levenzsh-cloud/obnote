const items: string[] = ["甲", "乙"];
export const result = <View style={{ gap: 8 }}>{items.map((t) => <Text key={t}>{t}</Text>)}</View>;
