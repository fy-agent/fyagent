import { useAppearance } from "../../shared/features/useAppearance";
import { Button } from "../../shared/ui/Button";
import { MoonGlyph, SunGlyph } from "./ShellIcons";

export function ThemeToggle() {
  const { theme, toggle } = useAppearance();
  const label = theme === "light" ? "切换为深石墨深色" : "切换为暖纸白浅色";
  return (
    <Button
      className="fy-theme-toggle"
      data-testid="theme-toggle"
      aria-label={label}
      title={label}
      onClick={(event) =>
        toggle(
          event.currentTarget,
          event.detail > 0 ? { x: event.clientX, y: event.clientY } : undefined,
        )
      }
    >
      {theme === "light" ? <MoonGlyph size={20} /> : <SunGlyph size={20} />}
    </Button>
  );
}
