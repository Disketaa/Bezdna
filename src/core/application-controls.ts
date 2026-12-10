import { DiveState } from "./dive-state";
import { PlaybackControlState, TrackFeedbackState, VolumeState } from "./playback-controls";
import { SearchState } from "./search-state";
import { SettingsState } from "./settings-state";

function createApplicationControls() {
  return {
    dive: new DiveState(),
    search: new SearchState(),
    settings: new SettingsState(),
    feedback: new TrackFeedbackState(),
    transport: new PlaybackControlState(),
    progress: new PlaybackControlState(),
    volume: new VolumeState(),
    metadata: new PlaybackControlState(),
  };
}

export let applicationControls: ReturnType<typeof createApplicationControls> | null = null;

export function initializeApplicationControls(): NonNullable<typeof applicationControls> {
  applicationControls = createApplicationControls();
  return applicationControls;
}
