import { memo, useCallback, useEffect, useMemo, useState } from "react";
import { formatBytes, isDriveRoot, listFolders, listPhotos } from "../api/tauri";
import type {
  FolderEntry,
  LibraryMetadataFilter,
  ManualScanMode,
  NavSection,
  PhotoItem,
  ScanRoot,
} from "../types";
import {
  AlertTriangleIcon,
  CheckCircleIcon,
  ChevronRightIcon,
  EditIcon,
  FoldersIcon,
  HardDriveIcon,
  PhotoLibraryIcon,
  ScanCenterIcon,
  SearchIcon,
  SparklesIcon,
} from "../components/Icons";
import {
  Button,
  Dialog,
  EmptyState,
  NoticeBanner,
  PhotoThumb,
  StatusBadge,
  Surface,
} from "../components/ui";
import "./folders.css";

export interface FoldersPageProps {
  scanRoots: ScanRoot[];
  initialRootId?: number | null;
  isScanning?: boolean;
  rootError: string | null;
  onDismissError: () => void;
  onAddFolder: () => void;
  onLocateRoot?: (id: number) => void;
  onRenameRoot?: (id: number, label: string) => void;
  onToggleRoot: (id: number, enabled: boolean) => void;
  onRemoveRoot: (id: number) => void;
  onStartScan?: (rootIds?: number[], scanMode?: ManualScanMode) => void;
  onOpenInLibrary?: (filter: LibraryMetadataFilter) => void;
  onOpenPhoto?: (photoId: number) => void;
  onOpenScanPopup: () => void;
  onNavigate: (section: NavSection) => void;
}

const FOLDER_PAGE_SIZE = 48;

function FoldersPageInner({
  scanRoots,
  initialRootId = null,
  isScanning = false,
  rootError,
  onDismissError,
  onAddFolder,
  onLocateRoot,
  onRenameRoot,
  onToggleRoot,
  onRemoveRoot,
  onStartScan,
  onOpenInLibrary,
  onOpenPhoto,
  onOpenScanPopup,
  onNavigate,
}: FoldersPageProps) {
  const [treeFilter, setTreeFilter] = useState("");
  const [selectedRootId, setSelectedRootId] = useState<number | null>(initialRootId);
  const [selectedFolder, setSelectedFolder] = useState<FolderEntry | null>(null);
  const [expandedNodes, setExpandedNodes] = useState<Record<string, boolean>>({});
  const [childrenByKey, setChildrenByKey] = useState<Record<string, FolderEntry[]>>({});
  const [confirmRemove, setConfirmRemove] = useState<ScanRoot | null>(null);
  const [confirmToggle, setConfirmToggle] = useState<ScanRoot | null>(null);
  const [editingRoot, setEditingRoot] = useState<ScanRoot | null>(null);
  const [editLabelDraft, setEditLabelDraft] = useState("");
  const [confirmSaveEdit, setConfirmSaveEdit] = useState<{
    root: ScanRoot;
    nextLabel: string;
  } | null>(null);
  const [rootPhotos, setRootPhotos] = useState<PhotoItem[]>([]);
  const [hasMorePhotos, setHasMorePhotos] = useState(false);
  const [nextCursor, setNextCursor] = useState<string | null>(null);
  const [loadingPhotos, setLoadingPhotos] = useState(false);

  const filteredRoots = useMemo(() => {
    const q = treeFilter.trim().toLowerCase();
    if (!q) return scanRoots;
    return scanRoots.filter(
      (r) =>
        r.label.toLowerCase().includes(q) || r.path.toLowerCase().includes(q),
    );
  }, [scanRoots, treeFilter]);

  const selectedRoot = useMemo(() => {
    if (scanRoots.length === 0) return null;
    if (selectedRootId !== null) {
      const match = scanRoots.find((r) => r.id === selectedRootId);
      if (match) return match;
    }
    return scanRoots[0];
  }, [scanRoots, selectedRootId]);

  const totalPhotos = scanRoots.reduce((sum, r) => sum + r.photoCount, 0);

  useEffect(() => {
    if (initialRootId !== null) {
      setSelectedRootId(initialRootId);
      setSelectedFolder(null);
    }
  }, [initialRootId]);

  const loadFolderPhotos = useCallback(
    async (
      rootId: number,
      folderId: number | null,
      append: boolean,
      cursor: string | null = null,
    ) => {
      setLoadingPhotos(true);
      try {
        const page = await listPhotos({
          rootId,
          folderId: folderId ?? undefined,
          limit: FOLDER_PAGE_SIZE,
          offset: 0,
          cursor: append ? cursor : null,
          includeCounts: false,
          sort: "date-desc",
        });
        setRootPhotos((prev) => (append ? [...prev, ...page.items] : page.items));
        setHasMorePhotos(page.hasMore);
        setNextCursor(page.nextCursor ?? null);
      } catch {
        if (!append) {
          setRootPhotos([]);
          setHasMorePhotos(false);
          setNextCursor(null);
        }
      } finally {
        setLoadingPhotos(false);
      }
    },
    [],
  );

  useEffect(() => {
    if (!selectedRoot) {
      setRootPhotos([]);
      setHasMorePhotos(false);
      setNextCursor(null);
      setLoadingPhotos(false);
      return;
    }
    void loadFolderPhotos(selectedRoot.id, selectedFolder?.id ?? null, false, null);
  }, [selectedRoot?.id, selectedRoot?.photoCount, selectedFolder?.id, loadFolderPhotos]);

  const toggleExpandNode = useCallback(
    async (nodeKey: string, rootId: number, parentId: number | null) => {
      const willExpand = !expandedNodes[nodeKey];
      setExpandedNodes((prev) => ({ ...prev, [nodeKey]: willExpand }));
      if (willExpand && !childrenByKey[nodeKey]) {
        try {
          const kids = await listFolders(rootId, parentId);
          setChildrenByKey((prev) => ({ ...prev, [nodeKey]: kids }));
        } catch {
          setChildrenByKey((prev) => ({ ...prev, [nodeKey]: [] }));
        }
      }
    },
    [expandedNodes, childrenByKey],
  );

  const renderSubfolders = (parentKey: string, rootId: number, depth: number) => {
    if (!expandedNodes[parentKey]) return null;
    const children = childrenByKey[parentKey] ?? [];
    return children.map((folder) => {
      const fKey = `folder:${folder.id}`;
      const isSelected = selectedFolder?.id === folder.id;
      return (
        <div key={folder.id}>
          <div
            className="fld-tree-row"
            style={{ paddingLeft: `${depth * 14}px`, display: "flex", alignItems: "center" }}
          >
            {folder.hasChildren ? (
              <button
                type="button"
                className="icon-btn"
                style={{ width: 22, height: 22 }}
                aria-label={expandedNodes[fKey] ? `Collapse ${folder.name}` : `Expand ${folder.name}`}
                onClick={() => void toggleExpandNode(fKey, rootId, folder.id)}
              >
                <span style={{ transform: expandedNodes[fKey] ? "rotate(90deg)" : undefined, display: "inline-flex" }}>
                  <ChevronRightIcon size={12} />
                </span>
              </button>
            ) : (
              <span style={{ width: 22, flexShrink: 0 }} />
            )}
            <button
              type="button"
              className={`fld-folder-btn${isSelected ? " is-active" : ""}`}
              style={{ flex: 1 }}
              onClick={() => {
                setSelectedRootId(rootId);
                setSelectedFolder(folder);
              }}
              title={folder.path}
            >
              <FoldersIcon size={13} />
              <span className="fld-folder-name">{folder.name}</span>
              <span className="fld-folder-count">{folder.photoCount.toLocaleString()}</span>
            </button>
          </div>
          {renderSubfolders(fKey, rootId, depth + 1)}
        </div>
      );
    });
  };

  return (
    <div className="page-container page-container--dashboard">
      <header className="fld-header">
        <div>
          <h1>Folders</h1>
          <p>
            See where your photos are stored on this PC and manage which folders
            are included in scans.
          </p>
        </div>
        <div className="fld-header-actions">
          <StatusBadge tone={scanRoots.length > 0 ? "success" : "neutral"} dot>
            {scanRoots.length} {scanRoots.length === 1 ? "Folder" : "Folders"}
          </StatusBadge>
          <Button variant="secondary" onClick={onAddFolder}>
            + Add Folder
          </Button>
          <Button
            variant="secondary"
            leadingIcon={<PhotoLibraryIcon size={14} />}
            onClick={() => onNavigate("library")}
          >
            All Photos
          </Button>
          <Button
            variant="primary"
            leadingIcon={<ScanCenterIcon size={14} />}
            onClick={onOpenScanPopup}
          >
            {isScanning ? "Scan Details" : "Scan Photos"}
          </Button>
        </div>
      </header>

      {rootError && (
        <NoticeBanner
          tone="danger"
          title="Could not update folder"
          message={rootError}
          onDismiss={onDismissError}
        />
      )}

      <Surface padding="none" className="fld-shell">
        <div className="folders-split">
          <aside className="folders-tree-pane" aria-label="Included folders">
            <div className="folders-pane-header">
              <span>Folders to Scan</span>
              <span className="fld-tree-total">
                {totalPhotos.toLocaleString()}
              </span>
            </div>

            <div className="fld-tree-search">
              <SearchIcon size={13} />
              <input
                type="text"
                value={treeFilter}
                onChange={(e) => setTreeFilter(e.target.value)}
                placeholder="Filter folders..."
                aria-label="Filter folders"
              />
            </div>

            <div className="fld-tree-scroll">
              {filteredRoots.map((root) => {
                const rKey = `root:${root.id}`;
                const active = selectedRoot?.id === root.id && selectedFolder === null;
                const isDrive = isDriveRoot(root);
                return (
                  <div key={root.id}>
                    <div style={{ display: "flex", alignItems: "center" }}>
                      <button
                        type="button"
                        className="icon-btn"
                        style={{ width: 22, height: 22 }}
                        aria-label={expandedNodes[rKey] ? `Collapse ${root.label}` : `Expand ${root.label}`}
                        onClick={() => void toggleExpandNode(rKey, root.id, null)}
                      >
                        <span style={{ transform: expandedNodes[rKey] ? "rotate(90deg)" : undefined, display: "inline-flex" }}>
                          <ChevronRightIcon size={12} />
                        </span>
                      </button>
                      <button
                        type="button"
                        className={`fld-folder-btn${active ? " is-active" : ""}`}
                        style={{ flex: 1 }}
                        onClick={() => {
                          setSelectedRootId(root.id);
                          setSelectedFolder(null);
                        }}
                        title={root.path}
                      >
                        {isDrive ? (
                          <HardDriveIcon size={14} />
                        ) : (
                          <FoldersIcon size={14} />
                        )}
                        <span className="fld-folder-name">{root.label}</span>
                        <span className="fld-folder-count">
                          {root.available
                            ? root.photoCount.toLocaleString()
                            : "Unavailable"}
                        </span>
                      </button>
                    </div>
                    {renderSubfolders(rKey, root.id, 1)}
                  </div>
                );
              })}

              {filteredRoots.length === 0 && (
                <p className="fld-tree-empty">
                  {scanRoots.length === 0
                    ? "No folders added yet."
                    : "No matching folders found."}
                </p>
              )}
            </div>
          </aside>

          <div className="folders-content-pane" aria-label="Folder details">
            {selectedRoot ? (
              <>
                <div className="fld-breadcrumb-bar">
                  <nav className="fld-breadcrumbs" aria-label="Folder path">
                    {selectedRoot.path
                      .split("\\")
                      .filter(Boolean)
                      .map((seg, i, arr) => (
                        <span key={`${seg}-${i}`} className="fld-crumb">
                          {i > 0 && <ChevronRightIcon size={12} />}
                          <span
                            className={
                              i === arr.length - 1 ? "is-current" : ""
                            }
                          >
                            {seg}
                          </span>
                        </span>
                      ))}
                  </nav>
                  <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
                    {onStartScan && (
                      <>
                        <Button
                          size="sm"
                          variant="secondary"
                          leadingIcon={<ScanCenterIcon size={13} />}
                          disabled={isScanning || !selectedRoot.available}
                          title={
                            selectedRoot.available
                              ? `Run a Quick Scan on ${selectedRoot.label}`
                              : "Location is currently unavailable"
                          }
                          onClick={() => onStartScan([selectedRoot.id], "quick")}
                        >
                          Quick Scan
                        </Button>
                        <Button
                          size="sm"
                          variant="secondary"
                          leadingIcon={<SparklesIcon size={13} />}
                          disabled={isScanning || !selectedRoot.available}
                          title={
                            selectedRoot.available
                              ? `Run a Deep Scan (full EXIF/XMP & hash verify) on ${selectedRoot.label}`
                              : "Location is currently unavailable"
                          }
                          onClick={() => onStartScan([selectedRoot.id], "deep")}
                        >
                          Deep Scan
                        </Button>
                      </>
                    )}
                    {onRenameRoot && (
                      <Button
                        size="sm"
                        variant="secondary"
                        leadingIcon={<EditIcon size={13} />}
                        onClick={() => {
                          setEditingRoot(selectedRoot);
                          setEditLabelDraft(selectedRoot.label);
                        }}
                      >
                        Edit
                      </Button>
                    )}
                    <Button
                      size="sm"
                      variant="secondary"
                      onClick={() => setConfirmToggle(selectedRoot)}
                    >
                      {selectedRoot.enabled ? "Pause Scanning" : "Include in Scans"}
                    </Button>
                    <Button
                      size="sm"
                      variant="danger"
                      onClick={() => setConfirmRemove(selectedRoot)}
                    >
                      Remove
                    </Button>
                  </div>
                </div>

                <div className="fld-stats-strip">
                  <div className="fld-stat">
                    <span>Photos Found</span>
                    <strong>{selectedRoot.photoCount.toLocaleString()}</strong>
                  </div>
                  <div className="fld-stat">
                    <span>Total Size</span>
                    <strong>{formatBytes(selectedRoot.totalBytes)}</strong>
                  </div>
                  <div className="fld-stat">
                    <span>Status</span>
                    <strong
                      className={selectedRoot.available ? "fld-stat-ok" : ""}
                    >
                      {selectedRoot.available ? (
                        <>
                          <CheckCircleIcon size={13} /> Available
                        </>
                      ) : (
                        <>
                          <AlertTriangleIcon size={13} /> Unavailable
                        </>
                      )}
                    </strong>
                  </div>
                  <div className="fld-stat">
                    <span>Scanning</span>
                    <strong>
                      {selectedRoot.enabled ? "Included" : "Paused"}
                    </strong>
                  </div>
                </div>

                <div className="fld-content-body">
                  {!selectedRoot.available && (
                    <NoticeBanner
                      tone="warning"
                      title="Location currently unavailable"
                      message="This drive is currently unavailable. Its indexed photos have been preserved."
                      action={
                        onLocateRoot ? (
                          <Button
                            size="sm"
                            variant="secondary"
                            onClick={() => onLocateRoot(selectedRoot.id)}
                          >
                            Locate Folder
                          </Button>
                        ) : undefined
                      }
                    />
                  )}

                  {loadingPhotos ? (
                    <div className="fld-loading">Loading photos...</div>
                  ) : rootPhotos.length === 0 ? (
                    <EmptyState
                      compact
                      icon={<FoldersIcon size={20} />}
                      title="No photos found here yet"
                      description="Run a scan to discover photos inside this folder."
                      actions={
                        <Button
                          variant="primary"
                          size="sm"
                          leadingIcon={<ScanCenterIcon size={13} />}
                          onClick={onOpenScanPopup}
                        >
                          {isScanning ? "View Scan Progress" : "Start a Scan"}
                        </Button>
                      }
                    />
                  ) : (
                    <>
                      <div className="fld-content-head">
                        <h2>
                          {selectedFolder ? selectedFolder.name : selectedRoot.label}{" "}
                          <span>
                            (showing {rootPhotos.length} of{" "}
                            {(selectedFolder ? selectedFolder.photoCount : selectedRoot.photoCount).toLocaleString()})
                          </span>
                        </h2>
                        <Button
                          size="sm"
                          variant="subtle"
                          onClick={() => {
                            if (onOpenInLibrary) {
                              onOpenInLibrary({
                                rootId: selectedRoot.id,
                                folderId: selectedFolder?.id,
                                label: selectedFolder
                                  ? `Folder: ${selectedFolder.name}`
                                  : `Location: ${selectedRoot.label}`,
                              });
                            } else {
                              onNavigate("library");
                            }
                          }}
                        >
                          Open in Photo Library →
                        </Button>
                      </div>

                      <div className="fld-photo-grid">
                        {rootPhotos.map((photo) => (
                          <figure
                            key={photo.id}
                            className="fld-photo-card"
                            onClick={() => {
                              if (onOpenPhoto) {
                                onOpenPhoto(photo.id);
                              } else {
                                onNavigate("library");
                              }
                            }}
                          >
                            <div
                              className="fld-photo-thumb"
                              style={{
                                position: "relative",
                                background: "var(--bg-surface-subtle)",
                                overflow: "hidden",
                              }}
                            >
                              <PhotoThumb
                                photoId={photo.id}
                                fileName={photo.fileName}
                                extension={photo.extension}
                                className="fld-photo-thumb-img"
                              />
                              <span
                                className="fld-format-tag"
                                style={{ position: "relative", zIndex: 1 }}
                              >
                                {photo.formatGroup}
                              </span>
                            </div>
                            <figcaption>
                              <strong title={photo.fileName}>
                                {photo.fileName}
                              </strong>
                              <span>
                                {formatBytes(photo.sizeBytes)} ·{" "}
                                {photo.folderName}
                              </span>
                            </figcaption>
                          </figure>
                        ))}
                      </div>

                      {hasMorePhotos && selectedRoot && (
                        <div style={{ display: "flex", justifyContent: "center", paddingTop: 14 }}>
                          <Button
                            size="sm"
                            variant="secondary"
                            disabled={loadingPhotos}
                            onClick={() =>
                              void loadFolderPhotos(
                                selectedRoot.id,
                                selectedFolder?.id ?? null,
                                true,
                                nextCursor,
                              )
                            }
                          >
                            {loadingPhotos ? "Loading..." : "Load More Photos"}
                          </Button>
                        </div>
                      )}
                    </>
                  )}
                </div>
              </>
            ) : (
              <EmptyState
                icon={<FoldersIcon size={22} />}
                title="Folders will appear after you add or scan them"
                description="Choose a folder or drive to start finding your photos. Your original files are never modified."
                actions={
                  <>
                    <Button variant="primary" size="sm" onClick={onAddFolder}>
                      + Add Folder
                    </Button>
                    <Button
                      variant="secondary"
                      size="sm"
                      onClick={onOpenScanPopup}
                    >
                      Start a Scan
                    </Button>
                  </>
                }
              />
            )}
          </div>
        </div>
      </Surface>

      <Dialog
        open={editingRoot !== null}
        title="Edit Folder Label"
        description={
          editingRoot
            ? `Update the display name for "${editingRoot.path}" inside Photo Discovery. Your original folder on disk will not be renamed.`
            : undefined
        }
        onClose={() => setEditingRoot(null)}
        footer={
          <>
            <Button
              variant="secondary"
              size="sm"
              onClick={() => setEditingRoot(null)}
            >
              Cancel
            </Button>
            <Button
              variant="primary"
              size="sm"
              disabled={editLabelDraft.trim().length === 0}
              onClick={() => {
                if (!editingRoot) return;
                const trimmed = editLabelDraft.trim();
                if (!trimmed || trimmed === editingRoot.label) {
                  setEditingRoot(null);
                  return;
                }
                setConfirmSaveEdit({ root: editingRoot, nextLabel: trimmed });
                setEditingRoot(null);
              }}
            >
              Save Changes
            </Button>
          </>
        }
      >
        <input
          type="text"
          className="st-input"
          style={{ width: "100%" }}
          value={editLabelDraft}
          maxLength={80}
          onChange={(e) => setEditLabelDraft(e.target.value)}
          placeholder="Folder display name..."
          aria-label="Folder display name"
          autoFocus
        />
      </Dialog>

      <Dialog
        open={confirmSaveEdit !== null}
        title="Are you sure you want to save this edit?"
        description={
          confirmSaveEdit
            ? `Rename "${confirmSaveEdit.root.label}" to "${confirmSaveEdit.nextLabel}" in Photo Discovery? Your original folder on disk will stay untouched.`
            : undefined
        }
        onClose={() => setConfirmSaveEdit(null)}
        footer={
          <>
            <Button
              variant="secondary"
              size="sm"
              onClick={() => setConfirmSaveEdit(null)}
            >
              Cancel
            </Button>
            <Button
              variant="primary"
              size="sm"
              onClick={() => {
                if (confirmSaveEdit && onRenameRoot) {
                  onRenameRoot(confirmSaveEdit.root.id, confirmSaveEdit.nextLabel);
                }
                setConfirmSaveEdit(null);
              }}
            >
              Confirm Edit
            </Button>
          </>
        }
      />

      <Dialog
        open={confirmToggle !== null}
        title={
          confirmToggle?.enabled
            ? "Are you sure you want to pause scanning?"
            : "Are you sure you want to include this folder in scans?"
        }
        description={
          confirmToggle
            ? confirmToggle.enabled
              ? `Pause automatic and manual scans for "${confirmToggle.label}"? Its already-indexed photos will remain in your library.`
              : `Re-enable scanning for "${confirmToggle.label}" and check it for photo changes?`
            : undefined
        }
        onClose={() => setConfirmToggle(null)}
        footer={
          <>
            <Button
              variant="secondary"
              size="sm"
              onClick={() => setConfirmToggle(null)}
            >
              Cancel
            </Button>
            <Button
              variant="primary"
              size="sm"
              onClick={() => {
                if (confirmToggle) {
                  onToggleRoot(confirmToggle.id, !confirmToggle.enabled);
                }
                setConfirmToggle(null);
              }}
            >
              {confirmToggle?.enabled ? "Confirm Pause" : "Confirm Include"}
            </Button>
          </>
        }
      />

      <Dialog
        open={confirmRemove !== null}
        title="Are you sure you want to remove this folder?"
        description={
          confirmRemove
            ? `Remove "${confirmRemove.path}" from Photo Discovery? Its entries will be cleared from your library, while your original files on disk will never be modified or deleted.`
            : undefined
        }
        onClose={() => setConfirmRemove(null)}
        footer={
          <>
            <Button
              variant="secondary"
              size="sm"
              onClick={() => setConfirmRemove(null)}
            >
              Cancel
            </Button>
            <Button
              variant="danger"
              size="sm"
              onClick={() => {
                if (confirmRemove) {
                  onRemoveRoot(confirmRemove.id);
                }
                setConfirmRemove(null);
              }}
            >
              Confirm Delete
            </Button>
          </>
        }
      />
    </div>
  );
}

export const FoldersPage = memo(FoldersPageInner);
