import type { ButtonHTMLAttributes, ReactNode } from "react";

import { useOpenExternal } from "../provider";
import { Button } from "../../ui/Button";

type ExternalLinkButtonProps = {
  url?: string;
  children: ReactNode;
  errorTitle?: string;
  busyLabel?: string;
  onOpened?: () => void;
} & Omit<
  ButtonHTMLAttributes<HTMLButtonElement>,
  "children" | "onClick" | "type"
>;

export function ExternalLinkButton({
  url,
  children,
  errorTitle = "无法打开链接",
  busyLabel = "正在打开…",
  onOpened,
  disabled,
  className,
  ...props
}: ExternalLinkButtonProps) {
  const { openExternal, openingUrl } = useOpenExternal();
  const opening = Boolean(url) && openingUrl === url;

  return (
    <Button
      {...props}
      className={className}
      disabled={disabled || !url || openingUrl !== null}
      aria-busy={opening || undefined}
      onClick={() => {
        if (!url) return;
        void openExternal(url, { errorTitle, onOpened });
      }}
    >
      {opening ? busyLabel : children}
    </Button>
  );
}
