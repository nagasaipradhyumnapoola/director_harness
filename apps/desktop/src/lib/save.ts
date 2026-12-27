/** Hands a file to the browser, which saves it where the user keeps them. */
export function saveAs(blob: Blob, name: string) {
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = name;
  a.click();
  // The download reads it after this returns.
  setTimeout(() => URL.revokeObjectURL(url), 60_000);
}
