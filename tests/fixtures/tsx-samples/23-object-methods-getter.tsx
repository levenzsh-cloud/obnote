const obj = {
  run(x: string): string { return x.toUpperCase(); },
  get val(): number { return 42; },
};
export const result = [obj.run("ok"), obj.val];
