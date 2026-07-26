import type { UiLayoutCommitResult } from "../../state/layout/uiLayoutStore";

export async function createDockFolderAndMove(
  createFolder: () => Promise<UiLayoutCommitResult>,
  moveToFolder: () => Promise<UiLayoutCommitResult>,
): Promise<UiLayoutCommitResult> {
  const createResult = await createFolder();
  if (createResult.status !== "committed") return createResult;
  return moveToFolder();
}
