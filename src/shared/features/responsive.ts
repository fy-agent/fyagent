import { useMediaQuery } from "../ui/useMediaQuery";

const WIDE_FEATURE_LAYOUT = "(min-width: 1181px)";
const COMPACT_FEATURE_LAYOUT = "(max-width: 1024px)";

export function useWideFeatureLayout(): boolean {
  return useMediaQuery(WIDE_FEATURE_LAYOUT);
}

export function useCompactFeatureLayout(): boolean {
  return useMediaQuery(COMPACT_FEATURE_LAYOUT);
}
