import { useState, useMemo } from "react";
const [count] = useState<number>(41);
const doubled = useMemo(() => count * 2, [count]);
export const result = doubled + 1;
