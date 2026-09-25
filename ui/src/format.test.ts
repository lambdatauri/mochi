import {
  formatAperture,
  formatBytes,
  formatCaptureTime,
  formatFocalLength,
  formatShutter,
  plural,
} from "./format";

describe("format", () => {
  it("formats byte sizes", () => {
    expect(formatBytes(512)).toBe("512 B");
    expect(formatBytes(25_163_380)).toBe("24.0 MB");
    expect(formatBytes(1024 ** 4 * 3)).toBe("3.0 TB");
  });

  it("formats exposure values and hides unknown ones", () => {
    expect(formatShutter(1 / 250)).toBe("1/250 s");
    expect(formatShutter(2.5)).toBe("2.5 s");
    expect(formatShutter(0)).toBeNull();
    expect(formatAperture(2.8)).toBe("f/2.8");
    expect(formatAperture(null)).toBeNull();
    expect(formatFocalLength(35.4)).toBe("35 mm");
  });

  it("shows camera time without converting time zones", () => {
    expect(formatCaptureTime(Date.UTC(2026, 5, 10, 21, 7) / 1000)).toBe("2026-06-10 21:07");
    expect(formatCaptureTime(null)).toBeNull();
  });

  it("pluralizes counts", () => {
    expect(plural(1, "image")).toBe("1 image");
    expect(plural(1200, "copy", "copies")).toBe("1,200 copies");
  });
});
