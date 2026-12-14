import { render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import { ToastViewport } from "@/shared/ui/ToastViewport";

describe("toast presentation ownership", () => {
  it("announces current notifications without inventing actions or a second expiry timer", async () => {
    const message = { id: 1, title: "配置已保存", tone: "success" as const };
    const { rerender } = render(<ToastViewport messages={[message]} />);
    expect(screen.getByRole("status")).toHaveTextContent("配置已保存");
    expect(screen.queryByRole("button")).toBeNull();
    rerender(<ToastViewport messages={[]} />);
    await waitFor(() => expect(screen.queryByRole("status")).toBeNull());
    await waitFor(() => expect(document.querySelector(".fy-toast")).toBeNull());
  });

  it("announces error toasts assertively with role=alert and aria-live=assertive", () => {
    const message = {
      id: 2,
      title: "保存失败",
      description: "请检查必填项后重试",
      tone: "error" as const,
    };
    render(<ToastViewport messages={[message]} />);
    const alert = screen.getByRole("alert");
    expect(alert).toHaveAttribute("aria-live", "assertive");
    expect(alert).toHaveAttribute("aria-atomic", "true");
    expect(alert).toHaveTextContent("保存失败");
  });
});
