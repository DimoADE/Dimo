import { useEffect, useId, useRef, useState } from 'react';
import { Input } from '@/components/ui/input';

type FileTreeNameInputProps = {
  label: string;
  value: string;
  placeholder?: string;
  selectName?: boolean;
  error?: string | null;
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
      className="flex min-w-0 flex-1 flex-col gap-1"
      onPointerDown={(event) => event.stopPropagation()}
      onMouseDown={(event) => event.stopPropagation()}
      onClick={(event) => event.stopPropagation()}
    >
      <Input
        ref={inputRef}
        className="file-tree-name-input min-w-0"
        aria-label={label}
        aria-invalid={Boolean(error)}
        aria-describedby={error ? errorId : undefined}
        value={value}
        placeholder={placeholder}
        disabled={isSubmitting}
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
      {error ? (
        <span id={errorId} role="alert" className="text-xs text-destructive">
          {error}
        </span>
      ) : null}
    </div>
  );
}
