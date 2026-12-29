import { useEffect, useId, useRef, useState, type ReactNode } from 'react';
import { AlertCircle } from 'lucide-react';

type FileTreeNameInputProps = {
  label: string;
  value: string;
  placeholder?: string;
  selectName?: boolean;
  error?: string | null;
  depth?: number;
  icon?: ReactNode;
  nestedPathBadge?: string | null;
  onChange: (value: string) => void;
  onConfirm: () => Promise<void>;
  onCancel: () => void;
};

export function FileTreeNameInput({
  label,
  value,
  placeholder,
  selectName = false,
  error,
  depth = 1,
  icon,
  nestedPathBadge,
  onChange,
  onConfirm,
  onCancel,
}: FileTreeNameInputProps) {
  const inputRef = useRef<HTMLInputElement>(null);
  const errorId = useId();
  const submittingRef = useRef(false);
  const cancelledRef = useRef(false);
  const mountGuardActiveRef = useRef(true);
  const [isSubmitting, setIsSubmitting] = useState(false);

  useEffect(() => {
    mountGuardActiveRef.current = true;
    const focusInput = () => {
      const input = inputRef.current;
      if (!input) return;
      input.focus();
      if (selectName) {
        const extension = input.value.lastIndexOf('.');
        input.setSelectionRange(
          0,
          extension > 0 ? extension : input.value.length
        );
      }
    };

    focusInput();
    // Context menu pointerdown/click sequences can dispatch a follow-up focus
    // shift on the opening frame; re-assert focus once and only honor blur
    // after the opening frame settles.
    const rafId = window.requestAnimationFrame(() => {
      mountGuardActiveRef.current = false;
      if (
        !cancelledRef.current &&
        !submittingRef.current &&
        inputRef.current &&
        document.activeElement !== inputRef.current
      ) {
        focusInput();
      }
    });

    return () => {
      window.cancelAnimationFrame(rafId);
    };
  }, [selectName]);

  const confirm = async () => {
    if (submittingRef.current || cancelledRef.current) return;
    submittingRef.current = true;
    setIsSubmitting(true);
    try {
      await onConfirm();
    } finally {
      submittingRef.current = false;
      setIsSubmitting(false);
    }
  };

  return (
    <div
      className="file-tree-inline-new-wrap"
      onPointerDown={(event) => event.stopPropagation()}
      onMouseDown={(event) => event.stopPropagation()}
      onClick={(event) => event.stopPropagation()}
    >
      <div
        className="file-tree-row file-tree-inline-new-row"
        style={{ paddingLeft: `${depth * 10}px` }}
      >
        <span className="file-tree-spacer" aria-hidden />
        {icon ? (
          <span className="file-tree-icon" aria-hidden>
            {icon}
          </span>
        ) : null}
        <div
          className={`file-tree-name-field${error ? ' is-invalid' : ''}`}
          data-control-frame=""
          data-invalid={error ? 'true' : undefined}
        >
          <input
            ref={inputRef}
            type="text"
            className="file-tree-name-input bg-transparent"
            aria-label={label}
            aria-invalid={Boolean(error)}
            aria-describedby={error ? errorId : undefined}
            value={value}
            placeholder={placeholder}
            disabled={isSubmitting}
            spellCheck={false}
            autoComplete="off"
            onChange={(event) => {
              mountGuardActiveRef.current = false;
              onChange(event.target.value);
            }}
            onKeyDownCapture={(event) => {
              mountGuardActiveRef.current = false;
              if (event.nativeEvent.isComposing || event.keyCode === 229) {
                event.stopPropagation();
                return;
              }
              if (event.key === 'Escape') {
                event.preventDefault();
                event.stopPropagation();
                cancelledRef.current = true;
                onCancel();
              } else if (event.key === 'Enter') {
                event.preventDefault();
                event.stopPropagation();
                void confirm();
              }
            }}
            onBlur={() => {
              if (
                mountGuardActiveRef.current ||
                submittingRef.current ||
                cancelledRef.current
              ) {
                return;
              }
              if (value.trim()) {
                void confirm();
              } else {
                onCancel();
              }
            }}
          />
          {nestedPathBadge ? (
            <span className="file-tree-name-nested-badge">
              {nestedPathBadge}
            </span>
          ) : null}
        </div>
      </div>
      {error ? (
        <div
          id={errorId}
          role="alert"
          className="file-tree-inline-error"
          style={{ marginLeft: `${depth * 10 + 42}px` }}
        >
          <AlertCircle
            size={12}
            className="file-tree-inline-error-icon"
            aria-hidden
          />
          <span>{error}</span>
        </div>
      ) : null}
    </div>
  );
}
