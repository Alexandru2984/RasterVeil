// @vitest-environment node
import "fake-indexeddb/auto";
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
});
