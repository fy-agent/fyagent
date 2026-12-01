import { detectRuntime } from "./runtime";
import {
  subscribeTauriFileDrop,
  type NativeFileDropEvent,
} from "./tauri/fileDrop";

export type { NativeFileDropEvent };

export function subscribeNativeFileDrop(
  onEvent: (event: NativeFileDropEvent) => void,
): () => void {
  if (!detectRuntime().isNative) {
    return () => {};
  }
  return subscribeTauriFileDrop(onEvent);
}
