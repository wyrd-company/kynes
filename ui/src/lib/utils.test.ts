import { expect, test } from "vitest";
import { cn } from "./utils";

test("cn keeps the last of two conflicting Tailwind classes", () => {
  expect(cn("px-2", false, "px-4")).toBe("px-4");
});
