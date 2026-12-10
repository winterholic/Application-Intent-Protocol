export async function echo(input) {
  return { value: input.value };
}

export async function nul() {
  return { value: "left\u0000right" };
}

export async function large(input) {
  const value = {};
  for (const group of ["a", "b", "c", "d"]) {
    value[group] = {};
    for (const field of ["a", "b", "c", "d", "e", "f", "g", "h"]) {
      value[group][field] = Array(8).fill("x".repeat(4096));
    }
  }
  value.d.h[7] = "x".repeat(input.lastLength);
  return { value };
}
