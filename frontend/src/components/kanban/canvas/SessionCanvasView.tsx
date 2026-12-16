import '@xyflow/react/dist/style.css';

import { ReactFlowProvider } from '@xyflow/react';
import { SessionCanvasFlow } from './session-canvas/SessionCanvasFlow';
import type {
  SessionCanvasApi,
  SessionCanvasViewProps,
} from './session-canvas/types';

export type { SessionCanvasApi, SessionCanvasViewProps };

export function SessionCanvasView(props: SessionCanvasViewProps) {
  return (
    <ReactFlowProvider key={props.projectId}>
      <SessionCanvasFlow {...props} />
    </ReactFlowProvider>
  );
}
