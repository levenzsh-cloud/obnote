interface Task { text: string; done: boolean }
type Status = "todo" | "doing" | "done";
const task: Task = { text: "写插件", done: false };
const status: Status = "doing";
export const result = [task.text, status];
