export async function copyTextToClipboard(text: string, onError?: () => void): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    onError?.();
    return false;
  }
}
