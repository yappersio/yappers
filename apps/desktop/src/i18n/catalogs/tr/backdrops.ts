export const backdropMessages = {
  groups:{"scenes": "Sahneler", "cities": "Şehirler", "abstract": "Soyut", "generative": "Üretimler", "regions": "Bölgeler"},
  names:{"cologne": "Köln", "copenhagen": "Kopenhag", "istanbul": "İstanbul", "london": "Londra", "miami": "Miami", "new-york": "New York", "paris": "Paris", "rio-de-janeiro": "Rio de Janeiro", "rome": "Roma", "sydney": "Sidney", "vienna": "Viyana", "america": "Amerika", "anatolia": "Anadolu", "antarctica": "Antarktika", "australia": "Avustralya", "europe": "Avrupa"},
  scene:(number:number)=>`Sahne ${number}`,
  abstract:(number:number)=>`Soyut ${number}`,
  generative:(number:number)=>`Üretim ${number}`,
} as const;
