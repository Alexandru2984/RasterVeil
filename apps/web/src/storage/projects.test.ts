// @vitest-environment node
import "fake-indexeddb/auto";
import { openDB } from "idb";
import { describe, expect, it } from "vitest";
import { deleteProject, getProject, getProjectBytes, listProjects, putProject, renameProject } from "./projects";

describe("local project library", () => {
  it("stores, lists, renames and deletes projects", async () => {
    const bytes = new Uint8Array([82, 86, 76, 1, 2, 3]);
    await putProject({ id: "a", name: "First", width: 10, height: 20, thumbnail: null, autosave: false }, bytes, null);
    await new Promise((r) => setTimeout(r, 2));
    await putProject({ id: "b", name: "Second", width: 30, height: 40, thumbnail: null, autosave: true }, new Uint8Array([1]), null);

    const list = await listProjects();
    expect(list.map((p) => p.id)).toEqual(["b", "a"]);
    expect(list[1]?.size).toBe(6);

    const back = await getProjectBytes("a");
    expect(back && [...new Uint8Array(back)]).toEqual([...bytes]);

    await renameProject("a", "Renamed");
    expect((await getProject("a"))?.name).toBe("Renamed");

    const created = (await getProject("a"))?.created;
    await putProject({ id: "a", name: "Renamed", width: 10, height: 20, thumbnail: null, autosave: false }, bytes, null);
    expect((await getProject("a"))?.created).toBe(created);

    await deleteProject("a");
    expect(await getProject("a")).toBeNull();
    expect(await getProjectBytes("a")).toBeNull();
  });

  it("stores bytes and thumbnails as ArrayBuffers, which WebKit private windows accept", async () => {
    const view = new Uint8Array([9, 1, 2, 3, 4]).subarray(1);
    await putProject({ id: "c", name: "Third", width: 1, height: 1, thumbnail: null, autosave: false }, view, new Uint8Array([137, 80]));
    const raw = await openDB("rasterveil", 1);
    const data = await raw.get("data", "c");
    expect(data.bytes).toBeInstanceOf(ArrayBuffer);
    expect([...new Uint8Array(data.bytes)]).toEqual([1, 2, 3, 4]);
    expect((await raw.get("projects", "c")).thumbnail).toBeInstanceOf(ArrayBuffer);
    const thumb = (await getProject("c"))?.thumbnail;
    expect(thumb?.type).toBe("image/png");
    expect(thumb && [...new Uint8Array(await thumb.arrayBuffer())]).toEqual([137, 80]);
    raw.close();
  });

  it("reads libraries written with Blobs by earlier versions", async () => {
    const raw = await openDB("rasterveil", 1);
    await raw.put("projects", { id: "old", name: "Old", width: 1, height: 1, created: 1, updated: 1, size: 3, thumbnail: new Blob([new Uint8Array([7])], { type: "image/png" }), autosave: false });
    await raw.put("data", { id: "old", bytes: new Blob([new Uint8Array([4, 5, 6])]) });
    raw.close();
    const back = await getProjectBytes("old");
    expect(back && [...new Uint8Array(back)]).toEqual([4, 5, 6]);
    const thumb = (await getProject("old"))?.thumbnail;
    expect(thumb && [...new Uint8Array(await thumb.arrayBuffer())]).toEqual([7]);
  });
});
