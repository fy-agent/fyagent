import type { QueryClient } from "@tanstack/react-query";
import { useLayoutEffect, useRef, useState } from "react";
import type { FeaturePorts } from "../../shared/features/ports";
import type {
  BlockedModelTargetId,
  BlockedWriteMap,
  BlockedWriteRecord,
} from "./writeReceipts";
import {
  confirmReviewedTarget,
  reconcileBlockedTargets,
  type TargetReconciliationResult,
} from "./writeReconcile";

type Release = (targets: readonly BlockedModelTargetId[]) => void;

export function useReviewedRecovery(
  ports: FeaturePorts,
  client: QueryClient,
  open: boolean,
  blocks: BlockedWriteMap,
) {
  const [busy, setBusy] = useState(false);
  const [checks, setChecks] = useState(
    () => new Map<BlockedWriteRecord, TargetReconciliationResult>(),
  );
  const current = useRef(blocks);
  const operation = useRef<symbol | null>(null);
  useLayoutEffect(() => {
    current.current = blocks;
  }, [blocks]);
  const [session, setSession] = useState({ ports, client, open });
  if (
    session.ports !== ports ||
    session.client !== client ||
    session.open !== open
  ) {
    setSession({ ports, client, open });
    setBusy(false);
    setChecks(new Map());
  }
  useLayoutEffect(() => {
    return () => {
      operation.current = null;
    };
  }, [ports, client, open]);

  async function run(
    targets: readonly BlockedModelTargetId[],
    release: Release,
    approved?: BlockedWriteRecord,
  ) {
    if (!open || operation.current || !targets.length) return false;
    const review = approved && checks.get(approved);
    if (approved && (!review || !review.requiresExplicitConfirm)) return false;
    const token = Symbol();
    operation.current = token;
    const stillCurrent = (target: BlockedModelTargetId) =>
      operation.current === token &&
      !!blocks[target] &&
      current.current[target] === blocks[target];
    setBusy(true);
    try {
      const results =
        approved && review
          ? [
              await confirmReviewedTarget(
                ports,
                client,
                approved.target,
                approved,
                review,
                () => stillCurrent(approved.target),
              ),
            ]
          : await reconcileBlockedTargets(
              ports,
              client,
              targets,
              blocks,
              stillCurrent,
            );
      const valid = results.filter((item) => stillCurrent(item.target));
      if (!valid.length) return false;
      setChecks((prior) => {
        const next = new Map(prior);
        for (const result of valid) {
          const record = blocks[result.target];
          if (!record) continue;
          if (result.ok) next.delete(record);
          else next.set(record, result);
        }
        for (const record of next.keys()) {
          if (blocks[record.target] !== record) next.delete(record);
        }
        return next;
      });
      const recovered = valid
        .filter((item) => item.ok)
        .map((item) => item.target);
      if (recovered.length) release(recovered);
      return true;
    } finally {
      if (operation.current === token) {
        operation.current = null;
        setBusy(false);
      }
    }
  }

  return {
    busy,
    feedback: (record: BlockedWriteRecord) => checks.get(record),
    check: (targets: readonly BlockedModelTargetId[], release: Release) =>
      run(targets, release),
    confirm: (record: BlockedWriteRecord, release: Release) =>
      run([record.target], release, record),
  };
}
