import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import { RootError } from "@/app/RootError";
import { Badge, InlineNotice, Input } from "@/shared/ui/primitives";

describe("shared control read/write and assertive error contracts", () => {
  it("exposes assertive live announcements for error notices and RootError", () => {
    render(
      <>
        <InlineNotice tone="error">配置校验未通过，请补充服务地址</InlineNotice>
        <InlineNotice tone="info">正在读取配置</InlineNotice>
        <RootError />
      </>,
    );

    const alerts = screen.getAllByRole("alert");
    expect(alerts.length).toBe(2);
    for (const alert of alerts) {
      expect(alert).toHaveAttribute("aria-live", "assertive");
    }
    const status = screen.getByRole("status");
    expect(status).toHaveAttribute("aria-live", "polite");
  });

  it("preserves native read-only, disabled, and invalid attributes on Input", () => {
    render(
      <>
        <Input aria-label="只读路径" value="/tmp/config.toml" readOnly />
        <Input aria-label="禁用字段" value="不可编辑" disabled />
        <Input aria-label="报错字段" aria-invalid="true" defaultValue="" />
      </>,
    );

    expect(screen.getByLabelText("只读路径")).toHaveAttribute("readonly");
    expect(screen.getByLabelText("禁用字段")).toBeDisabled();
    expect(screen.getByLabelText("报错字段")).toHaveAttribute(
      "aria-invalid",
      "true",
    );
  });

  it("supports ok and danger semantic badge tones", () => {
    render(
      <>
        <Badge tone="ok">已就绪</Badge>
        <Badge tone="danger">异常</Badge>
      </>,
    );
    expect(screen.getByText("已就绪")).toHaveClass("fy-control-badge-ok");
    expect(screen.getByText("异常")).toHaveClass("fy-control-badge-danger");
  });
});
