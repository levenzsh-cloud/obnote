let message = "";
try { throw new Error("出错"); } catch (e: any) { message = e.message; }
export const result = message;
