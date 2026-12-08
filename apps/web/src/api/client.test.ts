import { afterEach, describe, expect, it, vi } from "vitest";
import { api, ApiError, auth, cloud } from "./client";

afterEach(() => vi.unstubAllGlobals());

function respond(status: number, body: unknown, headers: Record<string, string> = { "content-type": "application/json" }) {
  const fetchMock = vi.fn(async () => new Response(body === null ? null : JSON.stringify(body), { status, headers }));
  vi.stubGlobal("fetch", fetchMock);
  return fetchMock;
}

describe("api client", () => {
  it("sends the CSRF header and JSON body on mutations", async () => {
    const f = respond(200, { message: "ok" });
    await auth.forgotPassword("a@example.com");
    const [url, init] = f.mock.calls[0] as unknown as [string, RequestInit];
    expect(url).toBe("/api/v1/auth/forgot-password");
    expect(init.method).toBe("POST");
    expect((init.headers as Record<string, string>)["X-Requested-With"]).toBe("rasterveil");
    expect(init.credentials).toBe("same-origin");
    expect(JSON.parse(String(init.body))).toEqual({ email: "a@example.com" });
  });

  it("maps structured errors", async () => {
    respond(409, { error: { code: "version_conflict", message: "Newer version exists", details: { current: 4 } } });
    const err = await api("POST", "/x").catch((e: unknown) => e);
    expect(err).toBeInstanceOf(ApiError);
    expect((err as ApiError).code).toBe("version_conflict");
    expect((err as ApiError).details).toEqual({ current: 4 });
  });

  it("reports network failures without throwing raw errors", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => Promise.reject(new TypeError("Failed to fetch"))));
    const err = (await api("GET", "/auth/me").catch((e: unknown) => e)) as ApiError;
    expect(err.code).toBe("network");
  });

  it("returns undefined for 204", async () => {
    respond(204, null, {});
    await expect(auth.logout()).resolves.toBeUndefined();
  });

  it("rejects malformed project ids before any request", () => {
    expect(() => cloud.rename("../../etc", "x")).toThrow(ApiError);
  });
});
