import { Navigate, createMemoryRouter, useLocation, type RouteObject } from "react-router";

import { DesktopShell } from "../shell/DesktopShell";
import { RouteError } from "./RouteError";
import {
  productLocationState,
  productRoutePaths,
  settingsRedirects,
  type RetiredSettingsSection,
} from "./routeDescriptors";
import {
  ActivityProductRoute,
  DevicesRoute,
  HomeProductRoute,
  MessagesProductRoute,
  PeopleRoute,
  ProductNotFoundRoute,
  ScopedSpacesProductRoute,
  SettingsProductRoute,
  SettingsRedirect,
} from "./routes";

const retiredSettings = Object.keys(settingsRedirects) as RetiredSettingsSection[];

/** Retired mobile landing keeps the current account binding and replaces its route. */
function LegacyYouRedirect() {
  const location = useLocation();
  return <Navigate to={productRoutePaths.home} replace state={location.state} />;
}

/**
 * The routed views inside the shell. A view that throws shows the route
 * error in the stage (design-system 10.18) while the shell stays; only a
 * failure of the shell itself replaces the whole window.
 */
const productRoutes: RouteObject[] = [
  {
    path: "you",
    element: <LegacyYouRedirect />,
  },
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
    path: productRoutePaths.messages.slice(1),
    element: <MessagesProductRoute view="bare" />,
  },
  {
    path: `${productRoutePaths.messages.slice(1)}/classic/:peerAccountId?`,
    element: <MessagesProductRoute view="classic" />,
  },
  {
    path: `${productRoutePaths.messages.slice(1)}/canvases/:canvasId`,
    element: <MessagesProductRoute view="canvas" />,
  },
  {
    path: productRoutePaths.spaces.slice(1),
    element: <ScopedSpacesProductRoute />,
  },
  {
    path: `${productRoutePaths.spaces.slice(1)}/:spaceId`,
    element: <ScopedSpacesProductRoute />,
  },
  {
    path: `${productRoutePaths.spaces.slice(1)}/:spaceId/channels/:channelId`,
    element: <ScopedSpacesProductRoute />,
  },
  {
    path: productRoutePaths.devices.slice(1),
    element: <DevicesRoute />,
  },
  {
    path: productRoutePaths.activity.slice(1),
    element: <ActivityProductRoute />,
  },
  ...retiredSettings.map(
    (section): RouteObject => ({
      path: `${productRoutePaths.settings.slice(1)}/${section}`,
      element: <SettingsRedirect section={settingsRedirects[section]} />,
    }),
  ),
  {
    path: `${productRoutePaths.settings.slice(1)}/:section?`,
    element: <SettingsProductRoute />,
  },
  {
    path: "*",
    element: <ProductNotFoundRoute />,
  },
];

export const productRouter = createMemoryRouter(
  [
    {
      path: "/",
      element: <DesktopShell />,
      errorElement: <RouteError />,
      children: [
        {
          errorElement: <RouteError inStage />,
          children: productRoutes,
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
