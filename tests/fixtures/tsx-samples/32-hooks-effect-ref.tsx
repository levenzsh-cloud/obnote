import { useEffect, useRef } from "react";
const ref = useRef<number>(0);
useEffect(() => { ref.current = 3; }, []);
export const result = ref.current;
