import {
  formatAperture,
  formatBytes,
  formatCaptureTime,
  formatFocalLength,
  formatHashing,
  formatIndexing,
  formatShutter,
  indexingActive,
  indexingPercent,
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

  it("formats indexing progress as files indexed out of the total", () => {
    const progress = { hashed: 1203, total: 4000, failed: 0, scanning: false, paused: 0, remainingBytes: null };
    expect(formatIndexing(progress)).toBe("1,203 of 4,000 files indexed (30%)");
    expect(indexingActive(progress)).toBe(true);
    expect(formatIndexing({ ...progress, hashed: 0, total: 0, scanning: true })).toBe("Scanning…");
    expect(indexingPercent({ ...progress, hashed: 3999 })).toBe(99);
    // Failed files are done, so they do not keep indexing active.
    expect(indexingActive({ ...progress, hashed: 3998, failed: 2 })).toBe(false);
  });

  it("formats hashing speed, data left, and time left as they become known", () => {
    const progress = {
      hashed: 10, total: 100, failed: 0, scanning: false, paused: 0, remainingBytes: 30 * 1024 ** 3,
    };
    expect(formatHashing(null, progress)).toBe("30.0 GB left");
    expect(formatHashing(null, { ...progress, remainingBytes: null })).toBeNull();
    const speed = { bytesPerSecond: 85 * 1024 ** 2, filesPerSecond: 2.5, secondsLeft: 725 };
    expect(formatHashing(speed, progress)).toBe("85.0 MB/s · 30.0 GB left · about 12 min left");
    expect(formatHashing({ ...speed, secondsLeft: 20 }, progress)).toContain("less than a minute left");
    expect(formatHashing({ ...speed, secondsLeft: null }, { ...progress, remainingBytes: null }))
      .toBe("85.0 MB/s");
  });
});
