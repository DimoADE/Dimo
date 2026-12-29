import {
  useCallback,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
} from 'react';
import { useQuery } from '@tanstack/react-query';
import { useTranslation } from 'react-i18next';
import NiceModal, { useModal } from '@ebay/nice-modal-react';
import { TextArea } from '@astryxdesign/core/TextArea';
import { TextInput } from '@astryxdesign/core/TextInput';
import { pickHostDirectory } from '@/lib/hostFs';
import {
  AlertCircle,
  ChevronDown,
  ChevronRight,
  Folder,
  FolderOpen,
  FolderPlus,
  GitBranch,
  Loader2,
  Search,
  X,
} from 'lucide-react';
import type { Project } from 'shared/types';
import { Alert, AlertDescription } from '@/components/ui/alert';
import { Button } from '@/components/ui/button';
import { Checkbox } from '@/components/ui/checkbox';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { toast } from '@/components/ui/toast';
import { useProjectMutations } from '@/hooks/useProjectMutations';
import { projectsApi, repoApi } from '@/lib/api';
import { ConfirmDialog } from '@/components/dialogs/shared/ConfirmDialog';
import { FolderPickerDialog } from '@/components/dialogs/shared/FolderPickerDialog';
import { Skeleton } from '@/components/ui/skeleton';
import type { ProjectImportPreview } from '@/lib/api/projects';
import { defineModal } from '@/lib/modals';
import { joinLocalPath, normalizeDisplayPath } from '@/utils/displayPath';

export interface ProjectFormDialogProps {
  autoOpenFolderPicker?: boolean;
  initialFolderPath?: string;
}

export type ProjectFormDialogResult =
  | { status: 'saved'; project: Project }
  | { status: 'canceled' };

function setReadOnly(input: HTMLInputElement | null) {
  if (input) input.readOnly = true;
}

interface ProjectPathPreviewProps {
  label: string;
  placeholder: string;
  value: string;
}

function ProjectPathPreview({
  label,
  placeholder,
  value,
}: ProjectPathPreviewProps) {
  return (
    <div className="min-w-0 flex-1" title={normalizeDisplayPath(value)}>
      <TextInput
        ref={setReadOnly}
        label={label}
        isLabelHidden
        size="sm"
        value={value}
        placeholder={placeholder}
        onChange={() => undefined}
        width="100%"
        aria-readonly="true"
        className="[&_input]:cursor-default [&_input]:truncate [&_input]:font-mono [&_input]:text-xs [&_input]:text-muted-foreground"
      />
    </div>
  );
}

function getPathName(path: string): string {
  const normalized = normalizeDisplayPath(path).replace(/[\\/]+$/, '');
  if (!normalized) return '';
  const parts = normalized.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] ?? normalized;
}

function normalizePathForCompare(path: string | null | undefined): string {
  let normalized = normalizeDisplayPath(path).trim().replace(/\\/g, '/');
  if (/^\/\/\?\/unc\//i.test(normalized)) {
    normalized = `//${normalized.slice(8)}`;
  } else if (normalized.startsWith('//?/')) {
    normalized = normalized.slice(4);
  }
  if (!normalized) return '';
  if (/^\/+$/.test(normalized)) {
    return '/';
  }
  if (/^[a-zA-Z]:\/+$/.test(normalized)) {
    return `${normalized.slice(0, 2).toLowerCase()}/`;
  }
  normalized = normalized.replace(/\/+$/, '');
  return /^[a-zA-Z]:/.test(normalized) || normalized.startsWith('//')
    ? normalized.toLowerCase()
    : normalized;
}

function isDuplicateLinkError(error: unknown): boolean {
  const message = error instanceof Error ? error.message : String(error ?? '');
  return /already\s*(linked|exists?)|duplicate|unique\s*constraint/i.test(
    message
  );
}

function toFolderName(projectName: string): string {
  const invalidCharacters = new Set([
    '<',
    '>',
    ':',
    '"',
    '/',
    '\\',
    '|',
    '?',
    '*',
  ]);

  return Array.from(projectName)
    .map((character) =>
      invalidCharacters.has(character) || character.charCodeAt(0) < 32
        ? '-'
        : character
    )
    .join('')
    .trim()
    .replace(/\s+/g, ' ')
    .replace(/[. ]+$/g, '');
}

function createReadme(projectName: string, projectDescription: string): string {
  const description = projectDescription.trim();

  return [
    `# ${projectName}`,
    '',
    description || 'Project created with Dimo.',
    '',
  ].join('\n');
}

const GITIGNORE_TEMPLATE = [
  'node_modules/',
  'dist/',
  'build/',
  '.env',
  '.env.*',
  '*.log',
  '.DS_Store',
  'Thumbs.db',
  '',
].join('\n');

const MIT_LICENSE_TEMPLATE = [
  'MIT License',
  '',
  `Copyright (c) ${new Date().getFullYear()}`,
  '',
  'Permission is hereby granted, free of charge, to any person obtaining a copy',
  'of this software and associated documentation files (the "Software"), to deal',
  'in the Software without restriction, including without limitation the rights',
  'to use, copy, modify, merge, publish, distribute, sublicense, and/or sell',
  'copies of the Software, and to permit persons to whom the Software is',
  'furnished to do so, subject to the following conditions:',
  '',
  'The above copyright notice and this permission notice shall be included in all',
  'copies or substantial portions of the Software.',
  '',
  'THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR',
  'IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,',
  'FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE',
  'AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER',
  'LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,',
  'OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE',
  'SOFTWARE.',
  '',
].join('\n');

const ProjectFormDialogImpl = NiceModal.create<ProjectFormDialogProps>(
  ({ autoOpenFolderPicker = false, initialFolderPath }) => {
    const { t } = useTranslation(['dialogs', 'common']);
    const modal = useModal();
    const isOpenExistingFolderMode =
      autoOpenFolderPicker || Boolean(initialFolderPath);
    const { createProject } = useProjectMutations();

    const [projectName, setProjectName] = useState('');
    const [projectDescription, setProjectDescription] = useState('');
    const [parentFolderPath, setParentFolderPath] = useState('');
    const [selectedFolderPath, setSelectedFolderPath] = useState('');
    const [selectedFolderIsGitRepo, setSelectedFolderIsGitRepo] = useState<
      boolean | null
    >(null);
    const [includeReadme, setIncludeReadme] = useState(true);
    const [includeGitignore, setIncludeGitignore] = useState(true);
    const [includeLicense, setIncludeLicense] = useState(false);
    const [isPickingFolder, setIsPickingFolder] = useState(false);
    const [isSubmitting, setIsSubmitting] = useState(false);
    const [error, setError] = useState('');
    const [initGitRepo, setInitGitRepo] = useState(false);
    const [importPreview, setImportPreview] =
      useState<ProjectImportPreview | null>(null);
    const [isScanningChildren, setIsScanningChildren] = useState(false);
    const [selectedChildPaths, setSelectedChildPaths] = useState<string[]>([]);
    const [crossLinkChildren, setCrossLinkChildren] = useState(true);
    const [isLinkedSectionOpen, setIsLinkedSectionOpen] = useState(false);
    const [linkedProjectSearch, setLinkedProjectSearch] = useState('');
    const [selectedLinkedProjectIds, setSelectedLinkedProjectIds] = useState<
      string[]
    >([]);
    const [linkedExternalPaths, setLinkedExternalPaths] = useState<string[]>(
      []
    );

    const linkedPanelId = useId();
    const hasAutoOpenedFolderRef = useRef(false);
    const isPickingExternalFolderRef = useRef(false);
    const previewRequestSeqRef = useRef(0);
    const folderName = toFolderName(projectName);
    const targetProjectPath = useMemo(() => {
      if (!parentFolderPath || !folderName) {
        return '';
      }

      return joinLocalPath(parentFolderPath, folderName);
    }, [folderName, parentFolderPath]);

    const currentTargetPath = isOpenExistingFolderMode
      ? selectedFolderPath
      : targetProjectPath;
    const currentTargetPathKey = useMemo(
      () => normalizePathForCompare(currentTargetPath),
      [currentTargetPath]
    );

    const { data: allProjects = [], isLoading: isLoadingLinkableProjects } =
      useQuery({
        queryKey: ['projects', 'linkable'],
        queryFn: () => projectsApi.getAll(),
        enabled: modal.visible && isLinkedSectionOpen,
      });

    const linkableProjects = useMemo(() => {
      return allProjects.filter((project) => {
        if (project.hidden || project.is_home) {
          return false;
        }
        const rootKey = normalizePathForCompare(project.root_path);
        if (!rootKey) {
          return false;
        }
        if (currentTargetPathKey && rootKey === currentTargetPathKey) {
          return false;
        }
        return true;
      });
    }, [allProjects, currentTargetPathKey]);

    const filteredLinkableProjects = useMemo(() => {
      const query = linkedProjectSearch.trim().toLowerCase();
      if (!query) {
        return linkableProjects;
      }
      return linkableProjects.filter((project) => {
        const nameMatch = project.name.toLowerCase().includes(query);
        const pathMatch = normalizeDisplayPath(project.root_path)
          .toLowerCase()
          .includes(query);
        return nameMatch || pathMatch;
      });
    }, [linkableProjects, linkedProjectSearch]);

    const effectiveLinkedProjectIds = useMemo(() => {
      if (!currentTargetPathKey) {
        return selectedLinkedProjectIds;
      }
      const excludedIds = new Set(
        allProjects
          .filter(
            (project) =>
              normalizePathForCompare(project.root_path) ===
              currentTargetPathKey
          )
          .map((project) => project.id)
      );
      return selectedLinkedProjectIds.filter((id) => !excludedIds.has(id));
    }, [allProjects, currentTargetPathKey, selectedLinkedProjectIds]);

    const effectiveLinkedExternalPaths = useMemo(() => {
      if (!currentTargetPathKey) {
        return linkedExternalPaths;
      }
      return linkedExternalPaths.filter(
        (folderPath) =>
          normalizePathForCompare(folderPath) !== currentTargetPathKey
      );
    }, [currentTargetPathKey, linkedExternalPaths]);

    const totalLinkedCount =
      effectiveLinkedProjectIds.length + effectiveLinkedExternalPaths.length;

    useEffect(() => {
      previewRequestSeqRef.current += 1;
      if (!modal.visible) {
        hasAutoOpenedFolderRef.current = false;
        setIsScanningChildren(false);
        return;
      }

      setProjectName('');
      setProjectDescription('');
      setParentFolderPath('');
      setSelectedFolderPath('');
      setSelectedFolderIsGitRepo(null);
      setInitGitRepo(false);
      setImportPreview(null);
      setIsScanningChildren(false);
      setSelectedChildPaths([]);
      setCrossLinkChildren(true);
      setIsLinkedSectionOpen(false);
      setLinkedProjectSearch('');
      setSelectedLinkedProjectIds([]);
      setLinkedExternalPaths([]);
      setIncludeReadme(true);
      setIncludeGitignore(true);
      setIncludeLicense(false);
      setIsPickingFolder(false);
      setIsSubmitting(false);
      setError('');
    }, [modal.visible, isOpenExistingFolderMode]);

    const applyExistingFolderPath = useCallback(async (selected: string) => {
      const reqSeq = ++previewRequestSeqRef.current;
      const normalizedSelected = normalizeDisplayPath(selected);
      const isGitRepo = await repoApi.checkGitRepoPath(normalizedSelected);
      if (previewRequestSeqRef.current !== reqSeq) {
        return;
      }
      setSelectedFolderPath(normalizedSelected);
      setSelectedFolderIsGitRepo(isGitRepo);
      setProjectName(getPathName(normalizedSelected));
      setInitGitRepo(false);
      setImportPreview(null);
      setSelectedChildPaths([]);
      setCrossLinkChildren(true);
      setIsScanningChildren(true);
      try {
        const preview = await projectsApi.previewImport(normalizedSelected);
        if (previewRequestSeqRef.current !== reqSeq) {
          return;
        }
        setImportPreview(preview);
      } catch {
        if (previewRequestSeqRef.current !== reqSeq) {
          return;
        }
        setImportPreview(null);
      } finally {
        if (previewRequestSeqRef.current === reqSeq) {
          setIsScanningChildren(false);
        }
      }
    }, []);

    const handlePickFolder = useCallback(async () => {
      setError('');
      let selected: string | null = null;
      try {
        setIsPickingFolder(true);
        selected = await pickHostDirectory({
          title: isOpenExistingFolderMode
            ? t('projectForm.pickFolderTitleExisting')
            : t('projectForm.pickFolderTitleNew'),
        });
      } catch (err) {
        setError(
          err instanceof Error ? err.message : t('projectForm.pickFolderFailed')
        );
        return;
      } finally {
        setIsPickingFolder(false);
      }
      if (!selected || typeof selected !== 'string') {
        return;
      }

      const normalizedSelected = normalizeDisplayPath(selected);

      if (isOpenExistingFolderMode) {
        try {
          await applyExistingFolderPath(normalizedSelected);
        } catch (err) {
          setError(
            err instanceof Error
              ? err.message
              : t('projectForm.pickFolderFailed')
          );
        }
        return;
      }

      setParentFolderPath(normalizedSelected);
    }, [applyExistingFolderPath, isOpenExistingFolderMode, t]);

    const handleAddExternalFolder = useCallback(async () => {
      if (isPickingExternalFolderRef.current) {
        return;
      }
      isPickingExternalFolderRef.current = true;
      try {
        const picked = await FolderPickerDialog.show({
          title: t('projectForm.addExternalFolderTitle'),
          description: t('projectForm.addExternalFolderDescription'),
        });
        if (!picked || typeof picked !== 'string') {
          return;
        }

        const normalized = normalizeDisplayPath(picked).trim();
        const pickedKey = normalizePathForCompare(normalized);
        if (!normalized || !pickedKey) {
          return;
        }

        if (currentTargetPathKey && pickedKey === currentTargetPathKey) {
          toast.warning(t('projectForm.cannotLinkCurrentFolder'));
          return;
        }

        const matchingProject = linkableProjects.find(
          (project) => normalizePathForCompare(project.root_path) === pickedKey
        );
        if (matchingProject) {
          setSelectedLinkedProjectIds((current) =>
            current.includes(matchingProject.id)
              ? current
              : [...current, matchingProject.id]
          );
          return;
        }

        setLinkedExternalPaths((current) => {
          if (
            current.some(
              (existing) => normalizePathForCompare(existing) === pickedKey
            )
          ) {
            return current;
          }
          return [...current, normalized];
        });
      } finally {
        isPickingExternalFolderRef.current = false;
      }
    }, [currentTargetPathKey, linkableProjects, t]);

    useEffect(() => {
      if (!modal.visible || hasAutoOpenedFolderRef.current) {
        return;
      }

      if (initialFolderPath) {
        hasAutoOpenedFolderRef.current = true;
        void applyExistingFolderPath(initialFolderPath).catch((err) => {
          setError(
            err instanceof Error
              ? err.message
              : t('projectForm.pickFolderFailed')
          );
        });
        return;
      }

      if (!autoOpenFolderPicker) {
        return;
      }

      hasAutoOpenedFolderRef.current = true;
      void handlePickFolder();
    }, [
      applyExistingFolderPath,
      autoOpenFolderPicker,
      handlePickFolder,
      initialFolderPath,
      modal.visible,
      t,
    ]);

    const handleCancel = () => {
      modal.resolve({ status: 'canceled' } as ProjectFormDialogResult);
      modal.hide();
    };

    const handleCreateNewProject = async () => {
      const finalProjectName = projectName.trim();

      if (!finalProjectName) {
        setError(t('projectForm.nameRequired'));
        return;
      }

      if (!folderName) {
        setError(t('projectForm.invalidFolderName'));
        return;
      }

      if (!parentFolderPath) {
        setError(t('projectForm.locationRequired'));
        return;
      }

      setError('');
      setIsSubmitting(true);

      try {
        const templates = {
          ...(includeReadme
            ? {
                readme: createReadme(finalProjectName, projectDescription),
              }
            : {}),
          ...(includeGitignore ? { gitignore: GITIGNORE_TEMPLATE } : {}),
          ...(includeLicense ? { license: MIT_LICENSE_TEMPLATE } : {}),
        };
        const project = await createProject.mutateAsync({
          name: finalProjectName,
          repositories: [],
          ...(effectiveLinkedProjectIds.length > 0
            ? { linkedProjectIds: effectiveLinkedProjectIds }
            : {}),
          ...(effectiveLinkedExternalPaths.length > 0
            ? { linkedExternalPaths: effectiveLinkedExternalPaths }
            : {}),
          init: {
            parentPath: parentFolderPath,
            folderName,
            templates:
              Object.keys(templates).length > 0 ? templates : undefined,
          },
        });
        modal.resolve({ status: 'saved', project } as ProjectFormDialogResult);
        modal.hide();
      } catch (err) {
        setError(
          err instanceof Error ? err.message : t('projectForm.createFailed')
        );
      } finally {
        setIsSubmitting(false);
      }
    };

    const handleOpenExistingFolder = async () => {
      const finalProjectName =
        projectName.trim() || getPathName(selectedFolderPath);

      if (!selectedFolderPath) {
        setError(t('projectForm.selectFolderRequired'));
        return;
      }

      const shouldInitGit = initGitRepo && selectedFolderIsGitRepo === false;
      if (shouldInitGit && (importPreview?.children.length ?? 0) > 0) {
        const confirmed = await ConfirmDialog.show({
          title: t('projectForm.nestedGitConfirmTitle'),
          message: t('projectForm.nestedGitConfirmMessage'),
          confirmText: t('projectForm.nestedGitConfirmAction'),
          cancelText: t('common:cancel'),
        });
        if (confirmed !== 'confirmed') {
          return;
        }
      }

      setError('');
      setIsSubmitting(true);

      try {
        if (shouldInitGit) {
          await repoApi.initAtPath({
            path: selectedFolderPath,
            display_name: finalProjectName,
          });
        }

        const repositories =
          selectedFolderIsGitRepo || shouldInitGit
            ? [
                {
                  display_name: finalProjectName,
                  git_repo_path: selectedFolderPath,
                },
              ]
            : [];

        const project = await createProject.mutateAsync({
          name: finalProjectName,
          rootPath: selectedFolderPath,
          repositories,
          ...(effectiveLinkedProjectIds.length > 0
            ? { linkedProjectIds: effectiveLinkedProjectIds }
            : {}),
          ...(effectiveLinkedExternalPaths.length > 0
            ? { linkedExternalPaths: effectiveLinkedExternalPaths }
            : {}),
        });

        const createdChildren: Project[] = [];
        for (const childPath of selectedChildPaths) {
          const child = importPreview?.children.find(
            (entry) => entry.path === childPath
          );
          if (!child) continue;
          const createdChild = await createProject.mutateAsync({
            name: child.name,
            rootPath: child.path,
            parentProjectId: project.id,
            repositories: [
              {
                display_name: child.name,
                git_repo_path: child.path,
              },
            ],
          });
          createdChildren.push(createdChild);
        }

        const uniqueChildIds = Array.from(
          new Set(createdChildren.map((child) => child.id))
        );
        if (crossLinkChildren && uniqueChildIds.length >= 2) {
          let crossLinkFailedCount = 0;
          for (const childId of uniqueChildIds) {
            const otherChildIds = uniqueChildIds.filter((id) => id !== childId);
            for (const otherId of otherChildIds) {
              try {
                await projectsApi.addLink(childId, {
                  target_project_id: otherId,
                });
              } catch (linkErr) {
                if (!isDuplicateLinkError(linkErr)) {
                  crossLinkFailedCount += 1;
                }
              }
            }
          }
          if (crossLinkFailedCount > 0) {
            toast.warning(t('projectForm.crossLinkPartialFailed'));
          }
        }

        modal.resolve({ status: 'saved', project } as ProjectFormDialogResult);
        modal.hide();
      } catch (err) {
        setError(
          err instanceof Error ? err.message : t('projectForm.openFolderFailed')
        );
      } finally {
        setIsSubmitting(false);
      }
    };

    const handleSubmit = () => {
      if (isOpenExistingFolderMode) {
        void handleOpenExistingFolder();
        return;
      }

      void handleCreateNewProject();
    };

    const isBusy = isSubmitting || isPickingFolder || createProject.isPending;
    const canSubmit = isOpenExistingFolderMode
      ? !!selectedFolderPath
      : !!projectName.trim() && !!parentFolderPath && !!folderName;
    const submitLabel = isOpenExistingFolderMode
      ? t('projectForm.submitOpenFolder')
      : t('projectForm.submitCreate');
    const discoveredChildPaths =
      importPreview?.children.map((child) => child.path) ?? [];
    const allDiscoveredChildrenSelected =
      discoveredChildPaths.length > 0 &&
      discoveredChildPaths.every((path) => selectedChildPaths.includes(path));

    const handleOpenChange = (openState: boolean) => {
      if (!openState && !isBusy) {
        handleCancel();
      }
    };

    return (
      <Dialog
        open={modal.visible}
        onOpenChange={handleOpenChange}
        className="welcome-project-form-surface border-0 sm:max-w-[640px]"
      >
        <DialogContent>
          <DialogHeader>
            <DialogTitle>
              {isOpenExistingFolderMode
                ? t('projectForm.titleExisting')
                : t('projectForm.titleNew')}
            </DialogTitle>
            <DialogDescription>
              {isOpenExistingFolderMode
                ? t('projectForm.descriptionExisting')
                : t('projectForm.descriptionNew')}
            </DialogDescription>
          </DialogHeader>

          <div className="space-y-4">
            {isOpenExistingFolderMode ? (
              <div className="flex flex-col gap-2">
                <div className="flex min-w-0 items-center gap-2">
                  <Label className="shrink-0">
                    {t('projectForm.folderLabel')}
                  </Label>
                  {selectedFolderPath && selectedFolderIsGitRepo !== null ? (
                    <p
                      className={
                        selectedFolderIsGitRepo
                          ? 'min-w-0 text-xs text-[hsl(var(--success))]'
                          : 'min-w-0 text-xs text-[hsl(var(--warning))]'
                      }
                    >
                      {selectedFolderIsGitRepo
                        ? t('projectForm.recognizedGitRepo')
                        : t('projectForm.notGitRepoHint')}
                    </p>
                  ) : null}
                </div>
                <div className="flex items-center gap-2">
                  <Button
                    type="button"
                    variant="ghost"
                    size="sm"
                    onClick={() => void handlePickFolder()}
                    disabled={isBusy}
                    className="gap-1.5 bg-[var(--surface-control-hover)] text-foreground hover:bg-foreground/[0.14]"
                  >
                    <FolderOpen className="h-3.5 w-3.5" />
                    {t('projectForm.chooseFolder')}
                  </Button>
                  <ProjectPathPreview
                    label={t('projectForm.folderLabel')}
                    value={selectedFolderPath}
                    placeholder={t('projectForm.noFolderSelected')}
                  />
                </div>
                {selectedFolderPath && selectedFolderIsGitRepo !== null ? (
                  <div className="flex flex-col gap-3">
                    {selectedFolderIsGitRepo === false ? (
                      <label className="flex items-center gap-2 text-sm">
                        <Checkbox
                          checked={initGitRepo}
                          onCheckedChange={(checked) =>
                            setInitGitRepo(checked === true)
                          }
                          disabled={isBusy}
                        />
                        {t('projectForm.initGitOptional')}
                      </label>
                    ) : null}
                    {initGitRepo &&
                    (importPreview?.children.length ?? 0) > 0 ? (
                      <Alert>
                        <AlertCircle className="h-4 w-4" />
                        <AlertDescription>
                          {t('projectForm.nestedGitWarning')}
                        </AlertDescription>
                      </Alert>
                    ) : null}
                    {isScanningChildren ? (
                      <div className="flex flex-col gap-2">
                        <Skeleton className="h-8 w-full" />
                        <Skeleton className="h-8 w-full" />
                      </div>
                    ) : null}
                    {importPreview && importPreview.children.length > 0 ? (
                      <div className="flex flex-col gap-2">
                        <div className="flex items-center justify-between gap-2">
                          <p className="text-sm font-medium">
                            {t('projectForm.discoveredGitRepos', {
                              count: importPreview.children.length,
                            })}
                          </p>
                          <Button
                            type="button"
                            size="sm"
                            variant="outline"
                            className="h-7 shrink-0 px-2 text-xs"
                            disabled={isBusy}
                            onClick={() =>
                              setSelectedChildPaths(
                                allDiscoveredChildrenSelected
                                  ? []
                                  : discoveredChildPaths
                              )
                            }
                          >
                            {allDiscoveredChildrenSelected
                              ? t('projectForm.deselectAll')
                              : t('projectForm.selectAll')}
                          </Button>
                        </div>
                        <div
                          data-testid="discovered-git-repos-list"
                          className="max-h-40 overflow-y-auto overscroll-contain rounded-lg border border-border"
                        >
                          <div className="flex flex-col gap-1 p-2">
                            {importPreview.children.map((child) => {
                              const checked = selectedChildPaths.includes(
                                child.path
                              );
                              return (
                                <label
                                  key={child.path}
                                  className="flex items-center gap-2 rounded-md px-2 py-1.5 text-sm hover:bg-muted/60"
                                >
                                  <span className="min-w-0 flex-1">
                                    <span className="block truncate font-medium">
                                      {child.name}
                                    </span>
                                    <span className="block truncate font-mono text-xs text-muted-foreground">
                                      {child.path}
                                    </span>
                                  </span>
                                  <Checkbox
                                    checked={checked}
                                    onCheckedChange={(value) => {
                                      setSelectedChildPaths((current) =>
                                        value === true
                                          ? [...current, child.path]
                                          : current.filter(
                                              (path) => path !== child.path
                                            )
                                      );
                                    }}
                                    disabled={isBusy}
                                  />
                                </label>
                              );
                            })}
                          </div>
                        </div>
                        {selectedChildPaths.length >= 2 ? (
                          <label className="flex items-center gap-2 text-sm text-foreground">
                            <Checkbox
                              checked={crossLinkChildren}
                              onCheckedChange={(checked) =>
                                setCrossLinkChildren(checked === true)
                              }
                              disabled={isBusy}
                            />
                            {t('projectForm.crossLinkChildren')}
                          </label>
                        ) : null}
                        <p className="text-xs text-muted-foreground">
                          {t('projectForm.discoveredGitReposHint')}
                        </p>
                      </div>
                    ) : null}
                  </div>
                ) : null}
              </div>
            ) : (
              <>
                <div className="space-y-2">
                  <Label>{t('projectForm.nameLabel')}</Label>
                  <TextInput
                    label={t('projectForm.nameLabel')}
                    isLabelHidden
                    value={projectName}
                    onChange={setProjectName}
                    placeholder={t('projectForm.namePlaceholder')}
                    isDisabled={isBusy}
                    hasAutoFocus
                    width="100%"
                    className="[&_input]:text-sm"
                  />
                </div>

                <div className="space-y-2">
                  <Label>{t('projectForm.descriptionLabel')}</Label>
                  <TextArea
                    label={t('projectForm.descriptionLabel')}
                    isLabelHidden
                    value={projectDescription}
                    onChange={setProjectDescription}
                    placeholder={t('projectForm.descriptionPlaceholder')}
                    rows={4}
                    isDisabled={isBusy}
                    width="100%"
                    className="project-form-description-field [&_textarea]:resize-none [&_textarea]:text-sm"
                  />
                </div>

                <div className="space-y-2">
                  <Label>{t('projectForm.locationLabel')}</Label>
                  <div className="flex items-center gap-2">
                    <Button
                      type="button"
                      variant="ghost"
                      size="sm"
                      onClick={() => void handlePickFolder()}
                      disabled={isBusy}
                      className="gap-1.5 bg-[var(--surface-control-hover)] text-foreground hover:bg-foreground/[0.14]"
                    >
                      <FolderOpen className="h-3.5 w-3.5" />
                      {t('projectForm.chooseLocation')}
                    </Button>
                    <ProjectPathPreview
                      label={t('projectForm.locationLabel')}
                      value={parentFolderPath}
                      placeholder={t('projectForm.noLocationSelected')}
                    />
                  </div>
                  {targetProjectPath ? (
                    <p className="truncate text-xs text-muted-foreground">
                      {t('projectForm.willCreate', { path: targetProjectPath })}
                    </p>
                  ) : null}
                </div>

                <div className="rounded-lg border bg-muted/20 p-3">
                  <div className="mb-2 flex items-center gap-2 text-sm font-medium">
                    <GitBranch className="h-4 w-4 text-muted-foreground" />
                    {t('projectForm.gitInitNote')}
                  </div>
                  <div className="space-y-2">
                    <label className="flex items-center gap-2 text-sm">
                      <Checkbox
                        checked={includeReadme}
                        onCheckedChange={(checked) =>
                          setIncludeReadme(checked === true)
                        }
                        disabled={isBusy}
                      />
                      {t('projectForm.createReadme')}
                    </label>
                    <label className="flex items-center gap-2 text-sm">
                      <Checkbox
                        checked={includeGitignore}
                        onCheckedChange={(checked) =>
                          setIncludeGitignore(checked === true)
                        }
                        disabled={isBusy}
                      />
                      {t('projectForm.createGitignore')}
                    </label>
                    <label className="flex items-center gap-2 text-sm">
                      <Checkbox
                        checked={includeLicense}
                        onCheckedChange={(checked) =>
                          setIncludeLicense(checked === true)
                        }
                        disabled={isBusy}
                      />
                      {t('projectForm.createLicense')}
                    </label>
                  </div>
                </div>
              </>
            )}

            <div className="space-y-2">
              <button
                type="button"
                aria-expanded={isLinkedSectionOpen}
                aria-controls={linkedPanelId}
                disabled={isBusy}
                onClick={() => setIsLinkedSectionOpen((open) => !open)}
                className="flex w-full items-center justify-between gap-2 rounded-md px-1 py-1.5 text-left text-sm text-foreground transition-colors duration-150 ease-out hover:bg-muted/60 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--focus-ring)] disabled:pointer-events-none disabled:opacity-50 motion-reduce:transition-none"
              >
                <span className="flex min-w-0 items-center gap-1.5">
                  {isLinkedSectionOpen ? (
                    <ChevronDown
                      className="h-4 w-4 shrink-0 text-muted-foreground"
                      aria-hidden="true"
                    />
                  ) : (
                    <ChevronRight
                      className="h-4 w-4 shrink-0 text-muted-foreground"
                      aria-hidden="true"
                    />
                  )}
                  <span className="truncate font-medium">
                    {t('projectForm.linkedSection')}
                  </span>
                </span>
                {totalLinkedCount > 0 ? (
                  <span className="shrink-0 text-xs tabular-nums text-muted-foreground">
                    {t('projectForm.linkedSelectedCount', {
                      count: totalLinkedCount,
                    })}
                  </span>
                ) : null}
              </button>

              {isLinkedSectionOpen ? (
                <div
                  id={linkedPanelId}
                  data-testid="linked-projects-panel"
                  className="space-y-3 rounded-lg border border-border bg-[var(--surface-dialog)] p-3"
                >
                  <div className="flex items-center gap-2">
                    <div className="relative min-w-0 flex-1">
                      <Search
                        className="pointer-events-none absolute left-2.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-muted-foreground"
                        aria-hidden="true"
                      />
                      <Input
                        type="text"
                        value={linkedProjectSearch}
                        onChange={(e) => setLinkedProjectSearch(e.target.value)}
                        placeholder={t('projectForm.searchExistingProjects')}
                        aria-label={t('projectForm.searchExistingProjects')}
                        disabled={isBusy}
                        className="h-8 rounded-md pl-8 text-sm"
                      />
                    </div>
                    <Button
                      type="button"
                      variant="outline"
                      size="sm"
                      onClick={() => void handleAddExternalFolder()}
                      disabled={isBusy}
                      className="raised-control h-8 shrink-0 gap-1.5"
                    >
                      <FolderPlus className="h-3.5 w-3.5" aria-hidden="true" />
                      {t('projectForm.addExternalFolder')}
                    </Button>
                  </div>

                  {isLoadingLinkableProjects ? (
                    <div className="flex flex-col gap-1.5">
                      <Skeleton className="h-8 w-full" />
                      <Skeleton className="h-8 w-full" />
                    </div>
                  ) : filteredLinkableProjects.length > 0 ? (
                    <div
                      data-testid="linkable-projects-list"
                      className="max-h-36 overflow-y-auto overscroll-contain"
                    >
                      <div className="flex flex-col gap-1">
                        {filteredLinkableProjects.map((item) => {
                          const checked = effectiveLinkedProjectIds.includes(
                            item.id
                          );
                          const displayPath = normalizeDisplayPath(
                            item.root_path
                          );
                          return (
                            <label
                              key={item.id}
                              className="flex cursor-pointer items-center gap-2 rounded-md px-2 py-1.5 text-sm transition-colors duration-150 ease-out hover:bg-muted/60 motion-reduce:transition-none"
                            >
                              <span className="min-w-0 flex-1">
                                <span className="block truncate text-sm font-medium text-foreground">
                                  {item.name}
                                </span>
                                <span className="block truncate font-mono text-xs text-muted-foreground">
                                  {displayPath}
                                </span>
                              </span>
                              <Checkbox
                                checked={checked}
                                onCheckedChange={(value) => {
                                  setSelectedLinkedProjectIds((current) =>
                                    value === true
                                      ? current.includes(item.id)
                                        ? current
                                        : [...current, item.id]
                                      : current.filter((id) => id !== item.id)
                                  );
                                }}
                                disabled={isBusy}
                              />
                            </label>
                          );
                        })}
                      </div>
                    </div>
                  ) : (
                    <p className="px-1 py-1 text-xs text-muted-foreground">
                      {linkedProjectSearch.trim()
                        ? t('projectForm.noMatchingProjects')
                        : t('projectForm.noLinkableProjects')}
                    </p>
                  )}

                  {effectiveLinkedExternalPaths.length > 0 ? (
                    <div
                      data-testid="linked-external-folders-list"
                      className="flex flex-col gap-1"
                    >
                      {effectiveLinkedExternalPaths.map((folderPath) => (
                        <div
                          key={folderPath}
                          className="flex items-center gap-2 rounded-md px-2 py-1.5 transition-colors duration-150 ease-out hover:bg-muted/60 motion-reduce:transition-none"
                        >
                          <Folder
                            className="h-4 w-4 shrink-0 text-muted-foreground"
                            aria-hidden="true"
                          />
                          <span
                            className="min-w-0 flex-1 truncate font-mono text-xs text-foreground"
                            title={folderPath}
                          >
                            {folderPath}
                          </span>
                          <Button
                            type="button"
                            variant="ghost"
                            size="icon"
                            disabled={isBusy}
                            aria-label={t('projectForm.removeExternalFolder', {
                              path: folderPath,
                            })}
                            onClick={() =>
                              setLinkedExternalPaths((current) =>
                                current.filter((item) => item !== folderPath)
                              )
                            }
                            className="h-6 w-6 shrink-0 text-muted-foreground hover:text-destructive"
                          >
                            <X className="h-3.5 w-3.5" aria-hidden="true" />
                          </Button>
                        </div>
                      ))}
                    </div>
                  ) : null}
                </div>
              ) : null}
            </div>

            {error ? (
              <Alert variant="destructive">
                <AlertCircle className="h-4 w-4" />
                <AlertDescription>{error}</AlertDescription>
              </Alert>
            ) : null}
          </div>

          <DialogFooter>
            <Button
              type="button"
              variant="outline"
              onClick={handleCancel}
              disabled={isBusy}
            >
              {t('common:cancel')}
            </Button>
            <Button
              type="button"
              onClick={handleSubmit}
              disabled={isBusy || !canSubmit}
            >
              {isBusy ? (
                <>
                  <Loader2 className="mr-2 h-4 w-4 animate-spin" />
                  {t('projectForm.processing')}
                </>
              ) : (
                submitLabel
              )}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    );
  }
);

export const ProjectFormDialog = defineModal<
  ProjectFormDialogProps,
  ProjectFormDialogResult
>(ProjectFormDialogImpl);
