import { useState, useEffect, View, Text, Checkbox } from "obnote";
interface Task { id: string; text: string; done: boolean }
const initial: Task[] = [{ id: "1", text: "甲", done: true }, { id: "2", text: "乙", done: false }];
function TaskView() {
  const [tasks] = useState<Task[]>(initial);
  const remaining = tasks.filter((t) => !t.done).length;
  return (
    <View style={{ gap: 8 }}>
      <Text>{remaining === 0 ? "全部完成" : `还剩 ${remaining} 项`}</Text>
      {tasks.map((task) => (
        <Checkbox key={task.id} checked={task.done} label={task.text} />
      ))}
      {tasks.length === 0 ? <Text muted>空</Text> : null}
    </View>
  );
}
export const result = TaskView();
