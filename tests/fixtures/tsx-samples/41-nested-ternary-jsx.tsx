const state: string = "loading";
export const result = state === "loading" ? <Text>加载中</Text> : state === "error" ? <Text>出错</Text> : <Text>完成</Text>;
