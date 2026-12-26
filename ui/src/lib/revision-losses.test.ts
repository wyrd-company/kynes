import { describe, expect, it } from "vitest";
import type { TemplateRevision, Terms } from "@/lib/api";
import { revisionLosses } from "@/lib/revision-losses";

const original: Terms = {
  label: "Release",
  "operator-choice": null,
  grants: [],
  directives: [],
  "lifetime-seconds": null,
  limits: null,
};

function revision(number: number, author: string, terms: Partial<Terms> = {}): TemplateRevision {
  return {
    ...original,
    ...terms,
    revision: number,
    "revised-by": author,
    "revised-at": "2026-12-26T00:00:00Z",
    "request-id": null,
  };
}

describe("what an approval would undo", () => {
  it("attributes lost edits to the revisions that introduced them", () => {
    const first = revision(1, "alice", { directives: ["Wait for CI.", "Notify release owners."] });
    const second = revision(2, "bob", { directives: ["Wait for CI.", "Check backups.", "Check backups."] });
    const third = revision(3, "charlie", { label: "Stable release", directives: second.directives });
    const draft = {
      ...first,
      label: "Release changes",
      directives: ["Wait for CI.", "Check backups.", "Notify release owners.", "Publish notes."],
    };
    expect(revisionLosses([first, second, third], draft)).toEqual([
      { revision: third, terms: [{ part: "Label", before: "Stable release", after: "Release changes" }] },
      {
        revision: second,
        terms: [
          {
            part: "Directives",
            directives: { removed: ["Check backups."], added: ["Notify release owners."], reordered: null },
          },
        ],
      },
    ]);
  });

  it("allows additions and edits to other fields while preserving intervening changes", () => {
    const first = revision(1, "alice", { limits: { "max-tokens": 5, "valid-for-seconds": 3600 } });
    const latest = revision(2, "bob", {
      limits: { "max-tokens": 10, "valid-for-seconds": 3600 },
      directives: ["Check backups."],
    });
    const draft = {
      ...latest,
      label: "Daily release",
      limits: { "max-tokens": 10, "valid-for-seconds": 7200 },
      directives: [...latest.directives, "Publish notes."],
    };
    expect(revisionLosses([first, latest], draft)).toEqual([]);
  });

  it("credits a newer revision that restored an earlier value", () => {
    const first = revision(1, "alice", { directives: ["Check backups."] });
    const second = revision(2, "bob", { label: "Nightly", directives: [] });
    const latest = revision(3, "charlie", { directives: first.directives });
    const draft = { ...original, label: "New label" };
    expect(revisionLosses([first, second, latest], draft)).toEqual([
      {
        revision: latest,
        terms: [
          { part: "Directives", directives: { removed: ["Check backups."], added: [], reordered: null } },
          { part: "Label", before: "Release", after: "New label" },
        ],
      },
    ]);
  });

  it("warns only about the ordering that approval would undo", () => {
    const first = revision(1, "alice", { directives: ["One", "Two", "Three", "Four"] });
    const latest = revision(2, "bob", { directives: ["Two", "One", "Three", "Four"] });
    const independent = { ...latest, directives: ["Two", "One", "Four", "Three"] };
    expect(revisionLosses([first, latest], independent)).toEqual([]);
    const reverting = { ...latest, directives: ["One", "Two", "Four", "Three"] };
    expect(revisionLosses([first, latest], reverting)).toEqual([
      {
        revision: latest,
        terms: [
          {
            part: "Directives",
            directives: { added: [], removed: [], previousOrder: ["Two", "One"], reordered: ["One", "Two"] },
          },
        ],
      },
    ]);
  });
});
