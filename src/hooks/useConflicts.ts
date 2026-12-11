import { useCallback, useEffect, useState } from "react";

import { listen, type UnlistenFn } from "@tauri-apps/api/event";

import { listConflicts } from "../lib/ipc";
import { EVT, type Conflict } from "../types/ipc";

interface UseConflicts {
  conflicts: Conflict[];
  /** True until the first list arrives. */
  loading: boolean;
  reload: () => Promise<void>;
}

/**
 * Conflitos pendentes, carregados no nível do App. Recarrega ao montar, sempre
 * que o backend emite `sync:conflict` e após uma resolução. Cada card de
 * emulador filtra os seus.
 */
export function useConflicts(): UseConflicts {
  const [conflicts, setConflicts] = useState<Conflict[]>([]);
  const [loading, setLoading] = useState(true);

  const reload = useCallback(async () => {
    try {
      setConflicts(await listConflicts());
    } catch {
      // sem conexão/erro: mantém a lista atual
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    // IIFE em vez de `void reload()` direto — ver comentário equivalente em
    // useSettings.ts (react-hooks/set-state-in-effect).
    void (async () => {
      await reload();
    })();
    let unlisten: UnlistenFn | undefined;
    listen(EVT.SYNC_CONFLICT, () => void reload())
      .then((fn) => {
        unlisten = fn;
      })
      .catch(() => {});
    return () => unlisten?.();
  }, [reload]);

  return { conflicts, loading, reload };
}
