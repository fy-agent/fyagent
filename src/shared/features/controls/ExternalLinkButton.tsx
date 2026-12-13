import { useState, type ButtonHTMLAttributes, type ReactNode } from "react";

import { useOpenExternal } from "../provider";
import { Button } from "../../ui/Button";

type ExternalLinkButtonProps = {
  url?: string;
  children: ReactNode;
  errorTitle?: string;
  busyLabel?: string;
  onOpened?: () => void;
  keepKeyboardFocus?: boolean;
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
  keepKeyboardFocus,
  disabled,
  className,
  ...props
}: ExternalLinkButtonProps) {
  const { openExternal, openingUrl } = useOpenExternal();
  const opening = Boolean(url) && openingUrl === url;
  const [keyboardOpen, setKeyboardOpen] = useState(false);
  const held = opening && keyboardOpen;

  return (
    <Button
      {...props}
      className={className}
      disabled={disabled || !url || (openingUrl !== null && !held)}
      aria-disabled={held || props["aria-disabled"]}
      aria-busy={opening || undefined}
      onClick={(event) => {
        if (!url || openingUrl !== null) return;
        if (
          keepKeyboardFocus &&
          event.detail === 0 &&
          event.currentTarget === document.activeElement
        ) {
          // Native disabled drops focus while the host opens the link.
          setKeyboardOpen(true);
          void openExternal(url, { errorTitle, onOpened }).finally(() =>
            setKeyboardOpen(false),
          );
          return;
        }
        void openExternal(url, { errorTitle, onOpened });
      }}
    >
      {opening ? busyLabel : children}
    </Button>
  );
}
