import { afterEach, describe, expect, it } from "vitest";
import { isQuotaError, notifyError, useUi } from "./ui";

describe("storage quota errors", () => {
  afterEach(() => useUi.setState({ toasts: [] }));

  it("recognizes quota exhaustion across browsers", () => {
    expect(isQuotaError(new DOMException("full", "QuotaExceededError"))).toBe(true);
    expect(isQuotaError(new DOMException("full", "NS_ERROR_DOM_QUOTA_REACHED"))).toBe(true);
    expect(isQuotaError(new DOMException("nope", "NotFoundError"))).toBe(false);
    expect(isQuotaError(new Error("QuotaExceededError"))).toBe(false);
  });

  it("explains a full storage instead of showing the raw error", () => {
    notifyError(new DOMException("The quota has been exceeded.", "QuotaExceededError"), "Could not save");
    const toast = useUi.getState().toasts.at(-1);
    expect(toast?.kind).toBe("error");
    expect(toast?.message).toMatch(/^Could not save: Browser storage is full/);
  });
});
