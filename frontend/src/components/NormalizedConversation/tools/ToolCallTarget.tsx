import {
  useLayoutEffect,
  useRef,
  useState,
  type KeyboardEvent,
  type MouseEvent,
  type ReactNode,
} from 'react';
import FileIcon from '@/components/FileIcon';
import { fileNameFromPath, looksLikeFilePath } from './toolCallPath';

export { fileNameFromPath, looksLikeFilePath };

type ToolCallTargetProps = {
  text: string;
  path?: string | null;
  isFolder?: boolean;
  showIcon?: boolean;
  suffix?: ReactNode;
  onClick?: () => void;
};

function stopRowToggle(event: MouseEvent<HTMLButtonElement>) {
  event.stopPropagation();
}

function stopRowKey(event: KeyboardEvent<HTMLButtonElement>) {
  event.stopPropagation();
}

export function ToolCallTarget({
  text,
  path,
  isFolder = false,
  showIcon = true,
  suffix,
  onClick,
}: ToolCallTargetProps) {
  const isPath = Boolean(path) || looksLikeFilePath(text);
  const resolvedPath = path || (isPath ? text : null);
  const label = resolvedPath ? fileNameFromPath(resolvedPath) : text;
  const title = resolvedPath || text;
  const labelRef = useRef<HTMLElement | null>(null);
  const [overflows, setOverflows] = useState(false);

  useLayoutEffect(() => {
    const node = labelRef.current;
    if (!node) return;

    const update = () => {
      setOverflows(node.scrollWidth - node.clientWidth > 1);
    };
    update();
    if (typeof ResizeObserver !== 'function') return undefined;
    let rafId: number | null = null;
    const scheduleUpdate = () => {
      if (typeof requestAnimationFrame !== 'function') {
        update();
        return;
      }
      if (rafId !== null) return;
      rafId = requestAnimationFrame(() => {
        rafId = null;
        update();
      });
    };
    const observer = new ResizeObserver(scheduleUpdate);
    if (typeof observer.observe !== 'function') return undefined;
    observer.observe(node);
    return () => {
      if (rafId !== null && typeof cancelAnimationFrame === 'function') {
        cancelAnimationFrame(rafId);
      }
      observer.disconnect();
    };
  }, [label]);

  const labelClass = overflows
    ? 'dimo-tool-call-target-label is-overflow'
    : 'dimo-tool-call-target-label';

  const name = onClick ? (
    <button
      type="button"
      ref={(node) => {
        labelRef.current = node;
      }}
      className={labelClass}
      title={title}
      aria-label={title}
      onClick={(event) => {
        stopRowToggle(event);
        onClick();
      }}
      onKeyDown={stopRowKey}
    >
      {label}
    </button>
  ) : (
    <span
      ref={(node) => {
        labelRef.current = node;
      }}
      className={labelClass}
      title={title}
    >
      {label}
    </span>
  );

  return (
    <span
      className="dimo-tool-call-target"
      data-resource-kind={
        resolvedPath ? (isFolder ? 'folder' : 'file') : undefined
      }
      data-resource-path={resolvedPath ?? undefined}
      data-resource-display-path={resolvedPath ?? undefined}
    >
      {showIcon && resolvedPath ? (
        <FileIcon
          filePath={resolvedPath}
          isFolder={isFolder}
          className="dimo-tool-call-file-icon"
        />
      ) : null}
      {name}
      {suffix ? (
        <span className="dimo-tool-call-target-suffix">{suffix}</span>
      ) : null}
    </span>
  );
}
