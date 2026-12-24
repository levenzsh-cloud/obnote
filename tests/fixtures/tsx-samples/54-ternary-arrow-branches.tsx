const annotated = true
  ? (x: string): string => x + "!"
  : (s: string) => s;
const empty = true ? (): string => "empty" : () => "other";
const multi = true ? (x: number, y: number): number => x + y : (a: number) => a;
const parenElseArrow = true ? (7) : (y: number) => y;
const jsx = true ? (<Text>是</Text>) : <Text>否</Text>;
export const result = [
  annotated("a"),
  empty(),
  multi(1, 2),
  parenElseArrow,
  jsx.children[0],
];
