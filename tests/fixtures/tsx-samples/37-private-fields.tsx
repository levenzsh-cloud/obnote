class Vault {
  #secret: number = 42;
  reveal(): number { return this.#secret; }
}
export const result = new Vault().reveal();
