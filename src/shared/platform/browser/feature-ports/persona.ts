import type { PersonaPort } from "../../../features/persona";

export type { PersonaPort } from "../../../features/persona";

const rejectNativeOnly = async (): Promise<never> => {
  const { PersonaPortError, PERSONA_NATIVE_ONLY_MESSAGE } = await import(
    "../../../features/persona"
  );
  throw new PersonaPortError("native_only", PERSONA_NATIVE_ONLY_MESSAGE);
};

export function createBrowserPersonaPort(): PersonaPort {
  return {
    read: rejectNativeOnly,
    save: rejectNativeOnly,
    preview: rejectNativeOnly,
    apply: rejectNativeOnly,
    cancel: rejectNativeOnly,
    undo: rejectNativeOnly,
  };
}
