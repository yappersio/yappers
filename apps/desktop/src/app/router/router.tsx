import { Navigate, createMemoryRouter } from "react-router";

import { DesktopShell } from "../shell/DesktopShell";
import { RouteError } from "./RouteError";
import {
  productLocationState,
  productRoutePaths,
} from "./routeDescriptors";
import {
  ActivityProductRoute,
  DevicesRoute,
  HomeProductRoute,
  MessagesProductRoute,
  PeopleRoute,
  ProductNotFoundRoute,
  SettingsProductRoute,
} from "./routes";

export const productRouter = createMemoryRouter(
  [
    {
      path: "/",
      element: <DesktopShell />,
      errorElement: <RouteError />,
      children: [
        {
          index: true,
          element: <Navigate to={productRoutePaths.home} replace />,
        },
        {
          path: productRoutePaths.home.slice(1),
          element: <HomeProductRoute />,
        },
        {
          path: productRoutePaths.people.slice(1),
          element: <PeopleRoute />,
        },
        {
          path: `${productRoutePaths.messages.slice(1)}/:peerAccountId?`,
          element: <MessagesProductRoute />,
        },
        {
          path: productRoutePaths.devices.slice(1),
          element: <DevicesRoute />,
        },
        {
          path: productRoutePaths.activity.slice(1),
          element: <ActivityProductRoute />,
        },
        {
          path: `${productRoutePaths.settings.slice(1)}/:section?`,
          element: <SettingsProductRoute />,
        },
        {
          path: "*",
          element: <ProductNotFoundRoute />,
        },
      ],
    },
  ],
  { initialEntries: [productRoutePaths.home] },
);

let activeAccountId: string | null = null;
let activationGeneration = 0;

export async function activateProductAccount(accountId: string): Promise<void> {
  if (activeAccountId === accountId) {
    return;
  }
  activationGeneration += 1;
  const generation = activationGeneration;
  await productRouter.navigate(productRoutePaths.home, {
    replace: true,
    state: productLocationState(accountId),
  });
  if (generation === activationGeneration) {
    activeAccountId = accountId;
  }
}
