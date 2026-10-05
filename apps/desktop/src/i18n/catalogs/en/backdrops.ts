export const backdropMessages = {
  groups:{"scenes": "Scenes", "cities": "Cities", "abstract": "Abstract", "generative": "Generative", "regions": "Regions"},
  names:{"cologne": "Cologne", "copenhagen": "Copenhagen", "istanbul": "Istanbul", "london": "London", "miami": "Miami", "new-york": "New York", "paris": "Paris", "rio-de-janeiro": "Rio de Janeiro", "rome": "Rome", "sydney": "Sydney", "vienna": "Vienna", "america": "America", "anatolia": "Anatolia", "antarctica": "Antarctica", "australia": "Australia", "europe": "Europe"},
  scene:(number:number)=>`Scene ${number}`,
  abstract:(number:number)=>`Abstract ${number}`,
  generative:(number:number)=>`Generative ${number}`,
} as const;
