async function fetchNames(): Promise<string[]> { return ["甲", "乙"]; }
export const result = (async () => {
  const names = await fetchNames();
  return <View>{names.map((n) => <Text key={n}>{n}</Text>)}</View>;
})();
