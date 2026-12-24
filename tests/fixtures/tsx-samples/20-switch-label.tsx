let out = "";
outer: for (let i = 0; i < 5; i++) {
  switch (i) { case 2: out += "二"; break outer; default: out += i; }
}
export const result = out;
