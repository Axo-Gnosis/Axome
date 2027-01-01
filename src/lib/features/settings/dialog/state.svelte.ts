import { untrack } from 'svelte'
import type { Attachment } from 'svelte/attachments'
import { invalidateSettingsLoad } from '../state/settings.svelte'
import { hostRootKey } from '$lib/utils/location'

let settingsOpen = $state(false)
let settingsPage = $state('appearance')
let openingFolder = $state<string | null>(null)
// Bumped by every explicit opening, so the dialog reloads settings even for the same host.
let openRevision = $state(0)
let mobileView = $state<'index' | 'detail'>('index')

export type ExtensionSettingsTarget = {
  hostFolder: string | null
  projectFolder: string | null
  id: string | null
}

export type ExtensionDetailTarget = {
  id: string
  project: boolean
}

export type ProviderDetailTarget = {
  id: string
  label: string
  initialQuery?: string
}

export type ArtifactDetailTarget = {
  hostId: string
  id: string
  title: string
  machineHost?: string | null
}

let extensionContext = $state.raw<{ host: string | null; projectFolder: string | null } | null>(null)
let extensionDetail = $state.raw<ExtensionDetailTarget | null>(null)
let providerDetail = $state.raw<ProviderDetailTarget | null>(null)
let artifactDetail = $state.raw<ArtifactDetailTarget | null>(null)
let scrollToProject = $state(false)

export function getArtifactDetail(): ArtifactDetailTarget | null {
  return artifactDetail
}

export function setArtifactDetail(detail: ArtifactDetailTarget | null): void {
  artifactDetail = detail
}

export function closeArtifactDetail(): void {
  artifactDetail = null
}

export function openArtifactSettings(target: ArtifactDetailTarget, folderPath: string | null): void {
  openSettings(folderPath)
  setSettingsPage('sharing')
  artifactDetail = target
}

export function getProviderDetail(): ProviderDetailTarget | null {
  return providerDetail
}

export function setProviderDetail(detail: ProviderDetailTarget | null): void {
  providerDetail = detail
}

export function closeProviderDetail(): void {
  providerDetail = null
}

export function getExtensionDetail(): ExtensionDetailTarget | null {
  return extensionDetail
}

export function setExtensionDetail(detail: ExtensionDetailTarget | null): void {
  extensionDetail = detail
  scrollToProject = false
}

export function closeExtensionDetail(): void {
  const wasProject = extensionDetail?.project ?? false
  extensionDetail = null
  scrollToProject = wasProject
}

export function isExtensionProjectScroll(): boolean {
  return scrollToProject
}

export function clearExtensionProjectScroll(): void {
  scrollToProject = false
}

export function getExtensionContextFolder(): string | null {
  return extensionContext ? extensionContext.projectFolder : openingFolder
}

export function getSettingsLoadFolder(activeFolder: string | null): string | null {
  return hostRootKey(extensionContext ? extensionContext.host : settingsOpen ? openingFolder : activeFolder)
}

export function openExtensionSettings(target: ExtensionSettingsTarget, folderPath: string | null): void {
  openSettings(folderPath)
  const host = hostRootKey(target.hostFolder ?? target.projectFolder)
  const currentFolder = getExtensionContextFolder()
  const projectFolder =
    target.projectFolder ?? (currentFolder && hostRootKey(currentFolder) === host ? currentFolder : null)
  setSettingsPage('extensions')
  extensionContext = { host, projectFolder }
  extensionDetail = target.id !== null ? { id: target.id, project: target.projectFolder !== null } : null
  scrollToProject = target.id === null && target.projectFolder !== null
}

/** Opens the settings dialog on `page`; an open dialog only switches page and keeps its host. */
export function openSettingsPage(page: string, folderPath: string | null): void {
  openSettings(folderPath)
  setSettingsPage(page)
}

/**
 * Opens `page` for `folderPath`'s host, even over a dialog already open elsewhere: any open
 * detail, its search and the extension host override go, and settings reload for that host.
 */
export function openSettingsPageFor(page: string, folderPath: string | null): void {
  extensionContext = null
  extensionDetail = null
  providerDetail = null
  artifactDetail = null
  scrollToProject = false
  settingsPage = page
  mobileView = 'detail'
  openingFolder = folderPath
  openRevision++
  settingsOpen = true
}

export function getSettingsMobileView(): 'index' | 'detail' {
  return mobileView
}

export function setSettingsMobileView(view: 'index' | 'detail'): void {
  mobileView = view
}

export function getSettingsOpenRevision(): number {
  return openRevision
}

export function getSettingsPage(): string {
  return settingsPage
}

export function setSettingsPage(page: string): void {
  if (page !== 'extensions') {
    extensionDetail = null
    scrollToProject = false
    // Providers stays on an extension's host: that is where its providers are managed.
    if (page !== 'providers') extensionContext = null
  }
  if (page !== 'providers') providerDetail = null
  if (page !== 'sharing') artifactDetail = null
  settingsPage = page
  mobileView = 'detail'
}

export function isSettingsOpen(): boolean {
  return settingsOpen
}

export function openSettings(folderPath: string | null): void {
  if (settingsOpen) return
  mobileView = 'index'
  openingFolder = folderPath
  settingsOpen = true
}

export function closeSettings(): void {
  if (!settingsOpen) return
  invalidateSettingsLoad()
  extensionContext = null
  extensionDetail = null
  providerDetail = null
  artifactDetail = null
  scrollToProject = false
  mobileView = 'index'
  openingFolder = null
  settingsOpen = false
}

/** A section of the open settings page, listed under its sidebar entry. */
export interface PageSection {
  id: string
  title: string
  element: HTMLElement
}

let sections = $state.raw<PageSection[]>([])

/** Sections of the open page in document order. */
export function getPageSections(): PageSection[] {
  return sections
}

/** Lists a section in the sidebar while its element is in the DOM. */
// Attachments run inside an effect; reading `sections` there would make the
// attachment re-run on every write it performs, so both updates are untracked.
export function trackSection(id: string, title: string): Attachment<HTMLElement> {
  return (element) => {
    const entry = { id, title, element }
    untrack(() => {
      sections = [...sections, entry].sort((a, b) =>
        a.element.compareDocumentPosition(b.element) & Node.DOCUMENT_POSITION_FOLLOWING ? -1 : 1
      )
    })
    return () => {
      untrack(() => {
        sections = sections.filter((section) => section !== entry)
      })
    }
  }
}
