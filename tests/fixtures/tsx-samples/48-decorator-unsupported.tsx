function observable(target: any) { return target; }
@observable
class Store { value = 1; }
export const result = new Store().value;
