import { token } from "nsh";

export type TypeSize = "2xs" | "xs" | "sm" | "base" | "lg";

/** NSH 0.9 treats custom type tokens as strings; resolve the theme's rem scale to points. */
export function fontSize(size: TypeSize): number {
  const value = token(`font-size-${size}`);
  return Number.parseFloat(value) * (value.endsWith("rem") ? 16 : 1);
}
