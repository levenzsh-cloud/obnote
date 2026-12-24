export const result = Promise.all([Promise.resolve(1), Promise.resolve(2)]).then(([a, b]) => a + b);
