import { act, renderHook } from "@testing-library/react";

import { readBoolean, readNumber, usePersistentBoolean, usePersistentNumber } from "./usePersistentState";

beforeEach(() => localStorage.clear());
afterEach(() => vi.restoreAllMocks());

it("reads the default when nothing is stored", () => {
  expect(readNumber("k", 200, 100, 300)).toBe(200);
  expect(readBoolean("b", false)).toBe(false);
});

it("falls back on unparsable or mistyped values", () => {
  for (const raw of ["not json", "NaN", "\"250\"", "true", "null", "[]"]) {
    localStorage.setItem("k", raw);
    expect(readNumber("k", 200, 100, 300)).toBe(200);
  }
  localStorage.setItem("b", "1");
  expect(readBoolean("b", false)).toBe(false);
});

it("clamps stored numbers into range", () => {
  localStorage.setItem("k", "9999");
  expect(readNumber("k", 200, 100, 300)).toBe(300);
  localStorage.setItem("k", "-5");
  expect(readNumber("k", 200, 100, 300)).toBe(100);
});

it("survives storage that throws", () => {
  vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => { throw new Error("denied"); });
  vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => { throw new Error("denied"); });
  const { result } = renderHook(() => usePersistentNumber("k", 200, 100, 300));
  expect(result.current[0]).toBe(200);
  act(() => result.current[2](250));
  expect(result.current[0]).toBe(250);
});

it("writes only on commit, clamped", () => {
  const { result } = renderHook(() => usePersistentNumber("k", 200, 100, 300));
  act(() => result.current[1](260));
  expect(result.current[0]).toBe(260);
  expect(localStorage.getItem("k")).toBeNull();
  act(() => result.current[2](999));
  expect(result.current[0]).toBe(300);
  expect(localStorage.getItem("k")).toBe("300");
});

it("persists a boolean", () => {
  const { result, unmount } = renderHook(() => usePersistentBoolean("b", false));
  act(() => result.current[1](true));
  expect(localStorage.getItem("b")).toBe("true");
  unmount();
  expect(renderHook(() => usePersistentBoolean("b", false)).result.current[0]).toBe(true);
});
