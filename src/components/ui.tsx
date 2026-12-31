import { useEffect, useState, type ButtonHTMLAttributes, type ReactNode } from "react";
import { photoThumbUrl } from "../api/tauri";
import { AlertTriangleIcon, CloseIcon, InfoIcon, PhotoLibraryIcon } from "./Icons";

export type BadgeTone =
  | "neutral"
  | "accent"
  | "success"
  | "warning"
  | "danger";

export interface SurfaceProps {
  children: ReactNode;
  className?: string;
  padding?: "none" | "xsm" | "sm" | "md" | "lg" | "xl";
  "aria-label"?: string;
}

export function Surface({
  children,
  className = "",
  padding = "md",
  "aria-label": ariaLabel,
}: SurfaceProps) {
  return (
    <section
      className={`surface surface--pad-${padding} ${className}`.trim()}
      aria-label={ariaLabel}
    >
      {children}
    </section>
  );
}

export type ButtonVariant = "primary" | "secondary" | "subtle" | "danger";
export type ButtonSize = "sm" | "md" | "lg";

export interface ButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  variant?: ButtonVariant;
  size?: ButtonSize;
  leadingIcon?: ReactNode;
  trailingIcon?: ReactNode;
}

export function Button({
  variant = "secondary",
  size = "md",
  leadingIcon,
  trailingIcon,
  className = "",
  children,
  type = "button",
  ...props
}: ButtonProps) {
  const buttonClassName = `btn btn--${variant} btn--${size} ${className}`.trim();

  return (
    <button
      type={type}
      className={buttonClassName}
      {...props}
    >
      {leadingIcon && <span className="btn-icon">{leadingIcon}</span>}
      <span>{children}</span>
      {trailingIcon && <span className="btn-icon">{trailingIcon}</span>}
    </button>
  );
}

export interface StatusBadgeProps {
  tone?: BadgeTone;
  children: ReactNode;
  dot?: boolean;
}

export function StatusBadge({
  tone = "neutral",
  children,
  dot = false,
}: StatusBadgeProps) {
  return (
    <span className={`badge badge--${tone}`}>
      {dot && <span className="badge-dot" aria-hidden="true" />}
      {children}
    </span>
  );
}

export interface EmptyStateProps {
  icon: ReactNode;
  title: string;
  description: string;
  actions?: ReactNode;
  footnote?: string;
  compact?: boolean;
}

export function EmptyState({
  icon,
  title,
  description,
  actions,
  footnote,
  compact = false,
}: EmptyStateProps) {
  return (
    <div
      className={`empty-state ${compact ? "empty-state--compact" : ""}`}
    >
      <div
        className="empty-state-icon"
        aria-hidden="true"
      >
        {icon}
      </div>
      <h3 className="empty-state-title">{title}</h3>
      <p className="empty-state-description">{description}</p>
      {actions && <div className="empty-state-actions">{actions}</div>}
      {footnote && <p className="empty-state-footnote">{footnote}</p>}
    </div>
  );
}

export interface ProgressBarProps {
  value: number | null; // null renders indeterminate bar
  tone?: "accent" | "success" | "warning" | "danger" | "neutral";
  label?: string;
}

export function ProgressBar({
  value,
  tone = "accent",
  label = "Progress",
}: ProgressBarProps) {
  const isIndeterminate = value === null;
  const clamped = isIndeterminate ? 0 : Math.max(0, Math.min(100, value));

  return (
    <div
      className={`progress-track progress-track--${tone}`}
      role="progressbar"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={isIndeterminate ? undefined : clamped}
    >
      <div
        className={`progress-fill ${
          isIndeterminate ? "progress-fill--indeterminate" : ""
        }`}
        style={isIndeterminate ? undefined : { width: `${clamped}%` }}
      />
    </div>
  );
}

export interface DialogProps {
  open: boolean;
  title: string;
  description?: string;
  onClose: () => void;
  children?: ReactNode;
  footer?: ReactNode;
}

export function Dialog({
  open,
  title,
  description,
  onClose,
  children,
  footer,
}: DialogProps) {
  useEffect(() => {
    if (!open) return;
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        onClose();
      }
    };
    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [open, onClose]);

  if (!open) return null;

  return (
    <div
      className="dialog-backdrop"
      role="presentation"
      onClick={(event) => {
        if (event.target === event.currentTarget) {
          onClose();
        }
      }}
    >
      <div
        className="dialog-panel"
        role="dialog"
        aria-modal="true"
        aria-labelledby="dialog-title"
      >
        <div className="dialog-header">
          <div>
            <h2 id="dialog-title" className="dialog-title">
              {title}
            </h2>
            {description && (
              <p className="dialog-description">{description}</p>
            )}
          </div>
          <button
            type="button"
            className="dialog-close"
            onClick={onClose}
            aria-label="Close dialog"
          >
            <CloseIcon size={16} />
          </button>
        </div>
        {children && <div className="dialog-body">{children}</div>}
        {footer && <div className="dialog-footer">{footer}</div>}
      </div>
    </div>
  );
}

export interface NoticeBannerProps {
  tone?: "danger" | "warning" | "info";
  title: string;
  message: string;
  action?: ReactNode;
  onDismiss?: () => void;
}

export function NoticeBanner({
  tone = "danger",
  title,
  message,
  action,
  onDismiss,
}: NoticeBannerProps) {
  return (
    <div
      className={`notice-banner notice-banner--${tone}`}
      role={tone === "danger" ? "alert" : "status"}
    >
      <span className="notice-banner-icon" aria-hidden="true">
        {tone === "info" ? (
          <InfoIcon size={16} />
        ) : (
          <AlertTriangleIcon size={16} />
        )}
      </span>
      <div className="notice-banner-body" style={{ flex: 1 }}>
        <span className="notice-banner-title">{title}</span>
        <span className="notice-banner-text">{message}</span>
      </div>
      {action}
      {onDismiss && (
        <button
          type="button"
          className="icon-btn"
          onClick={onDismiss}
          aria-label="Dismiss message"
          title="Dismiss"
        >
          <CloseIcon size={14} />
        </button>
      )}
    </div>
  );
}

export interface PhotoThumbProps {
  photoId: number;
  fileName: string;
  extension?: string;
  className?: string;
}

export function PhotoThumb({
  photoId,
  fileName,
  extension,
  className = "lib-thumb-img",
}: PhotoThumbProps) {
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    setFailed(false);
  }, [photoId]);

  if (failed) {
    return (
      <div className="lib-thumb-fallback" aria-hidden="true">
        <PhotoLibraryIcon size={20} />
        <span>{extension || "IMG"}</span>
      </div>
    );
  }

  return (
    <img
      src={photoThumbUrl(photoId)}
      alt={fileName}
      loading="lazy"
      decoding="async"
      className={className}
      onError={() => setFailed(true)}
    />
  );
}