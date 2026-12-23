import type { SVGProps } from "react";

type IconProps = SVGProps<SVGSVGElement> & { size?: number };

function SvgIcon({ size = 18, children, ...props }: IconProps) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.75}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      {...props}
    >
      {children}
    </svg>
  );
}

export function WorkbenchIcon({ size = 20, ...props }: IconProps) {
  return (
    <SvgIcon size={size} {...props}>
      <rect x="3.5" y="3.5" width="7" height="7" rx="1.5" />
      <rect x="13.5" y="3.5" width="7" height="7" rx="1.5" />
      <rect x="3.5" y="13.5" width="7" height="7" rx="1.5" />
      <rect x="13.5" y="13.5" width="7" height="7" rx="1.5" />
    </SvgIcon>
  );
}

export function KnowledgeIcon({ size = 20, ...props }: IconProps) {
  return (
    <SvgIcon size={size} {...props}>
      <path d="M4.5 5.5A2.5 2.5 0 0 1 7 3h12.5v16H7a2.5 2.5 0 0 0-2.5 2.5V5.5Z" />
      <path d="M4.5 18.5A2.5 2.5 0 0 1 7 16h12.5" />
      <path d="M9 7.5h6.5" />
    </SvgIcon>
  );
}

export function ConnectionsIcon({ size = 20, ...props }: IconProps) {
  return (
    <SvgIcon size={size} {...props}>
      <circle cx="6.5" cy="12" r="3" />
      <circle cx="17.5" cy="6.5" r="2.75" />
      <circle cx="17.5" cy="17.5" r="2.75" />
      <path d="M9.3 10.6 15 7.8" />
      <path d="M9.3 13.4 15 16.2" />
    </SvgIcon>
  );
}

export function SettingsIcon({ size = 19, ...props }: IconProps) {
  return (
    <SvgIcon size={size} {...props}>
      <circle cx="12" cy="12" r="3" />
      <path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09a1.65 1.65 0 0 0-1-1.51 1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09a1.65 1.65 0 0 0 1.51-1 1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33h.08a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82v.08a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1Z" />
    </SvgIcon>
  );
}

export function MenuIcon({ size = 18, ...props }: IconProps) {
  return (
    <SvgIcon size={size} {...props}>
      <path d="M4 7h16" />
      <path d="M4 12h16" />
      <path d="M4 17h16" />
    </SvgIcon>
  );
}

export function ChevronDownIcon({ size = 13, ...props }: IconProps) {
  return (
    <SvgIcon size={size} {...props}>
      <path d="m6 9 6 6 6-6" />
    </SvgIcon>
  );
}

export function SearchIcon({ size = 15, ...props }: IconProps) {
  return (
    <SvgIcon size={size} {...props}>
      <circle cx="11" cy="11" r="6.5" />
      <path d="m20 20-4.2-4.2" />
    </SvgIcon>
  );
}

export function AlertIcon({ size = 14, ...props }: IconProps) {
  return (
    <SvgIcon size={size} {...props}>
      <circle cx="12" cy="12" r="9" />
      <path d="M12 8v4.5" />
      <circle cx="12" cy="16" r="0.6" fill="currentColor" stroke="none" />
    </SvgIcon>
  );
}

export function MoonGlyph({ size = 20, ...props }: IconProps) {
  return (
    <SvgIcon size={size} {...props}>
      <path d="M20.5 14.5A8.5 8.5 0 1 1 9.5 3.5a6.75 6.75 0 0 0 11 11Z" />
    </SvgIcon>
  );
}

export function SunGlyph({ size = 20, ...props }: IconProps) {
  return (
    <SvgIcon size={size} {...props}>
      <circle cx="12" cy="12" r="4.25" />
      <path d="M12 2.75v2M12 19.25v2M4.93 4.93l1.42 1.42M17.65 17.65l1.42 1.42M2.75 12h2M19.25 12h2M4.93 19.07l1.42-1.42M17.65 6.35l1.42-1.42" />
    </SvgIcon>
  );
}

export function FingerprintIcon(props: IconProps) {
  return (
    <SvgIcon {...props}>
      <path d="M3 11a9 9 0 0 1 18 0v2m-18 1v1m3.2 3c.8-1.8.8-4.5.8-7a5 5 0 0 1 10 0c0 3.7.3 6 1.5 8M12 10.5c0 4.5-.7 8-2.2 10.5m4.4-4c0 1.6.3 3.2.9 4" />
    </SvgIcon>
  );
}

export function HistoryIcon(props: IconProps) {
  return (
    <SvgIcon {...props}>
      <path d="M3 5v5h5M3.5 10a9 9 0 1 1 1.8 8M12 7v5l3.5 2.5" />
    </SvgIcon>
  );
}
