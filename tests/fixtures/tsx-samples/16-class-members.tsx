class Counter {
  private count: number = 0;
  readonly label: string = "计数";
  inc(by: number = 1): number { this.count += by; return this.count; }
  get value(): number { return this.count; }
}
const counter = new Counter();
counter.inc(3);
export const result = [counter.label, counter.value];
