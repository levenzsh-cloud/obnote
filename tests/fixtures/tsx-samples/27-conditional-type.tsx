type IsString<T> = T extends string ? "yes" : "no";
const answer: IsString<string> = "yes";
export const result = answer;
