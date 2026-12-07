import type { CopiedSong } from '../ipc/types';

export interface LoopRegion {
  placementId: number;
  startBeat: number;
  endBeat: number;
}

class SelectionStore {
  selectedPlacementIds = $state<number[]>([]);
  loopSelectMode = $state(false);
  loopRegion = $state<LoopRegion | null>(null);
  loopCount = $state(4);
  clipboard = $state<CopiedSong[]>([]);

  get selectedPlacementId(): number | null {
    return this.selectedPlacementIds.length > 0
      ? this.selectedPlacementIds[this.selectedPlacementIds.length - 1]
      : null;
  }

  setSelectedPlacement(id: number | null) {
    this.selectedPlacementIds = id === null ? [] : [id];
  }

  replaceSelection(ids: number[]) {
    this.selectedPlacementIds = ids;
  }

  isPlacementSelected(id: number): boolean {
    return this.selectedPlacementIds.includes(id);
  }

  selectPlacement(id: number, mode: 'replace' | 'add' | 'toggle' = 'replace') {
    if (mode === 'replace') {
      this.selectedPlacementIds = [id];
    } else if (mode === 'add') {
      if (!this.selectedPlacementIds.includes(id)) {
        this.selectedPlacementIds = [...this.selectedPlacementIds, id];
      }
    } else {
      this.selectedPlacementIds = this.selectedPlacementIds.includes(id)
        ? this.selectedPlacementIds.filter((x) => x !== id)
        : [...this.selectedPlacementIds, id];
    }
  }

  clearPlacementSelection() {
    this.selectedPlacementIds = [];
    this.loopSelectMode = false;
    this.loopRegion = null;
  }

  setLoopSelectMode(enabled: boolean) {
    this.loopSelectMode = enabled;
    if (!enabled) {
      this.loopRegion = null;
    }
  }

  setLoopRegion(region: LoopRegion | null) {
    this.loopRegion = region;
  }

  setLoopCount(count: number) {
    this.loopCount = count;
  }

  setClipboard(songs: CopiedSong[]) {
    this.clipboard = songs;
  }

  prune(validIds: Set<number>) {
    if (this.selectedPlacementIds.length > 0) {
      const pruned = this.selectedPlacementIds.filter((id) => validIds.has(id));
      if (pruned.length !== this.selectedPlacementIds.length) {
        this.selectedPlacementIds = pruned;
      }
    }
    if (this.loopRegion && !validIds.has(this.loopRegion.placementId)) {
      this.loopRegion = null;
    }
  }
}

export const selectionStore = new SelectionStore();
