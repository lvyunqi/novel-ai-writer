// Existing projects locate manuscripts by sanitized volume and chapter names.
export const volumeFolder = (volume: string) => volume.replace(/[\\/:*?"<>|]/g, '_');
export const chapterFilename = (title: string) => volumeFolder(title) + '.md';
