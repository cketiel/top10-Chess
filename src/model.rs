use serde::{Deserialize, Serialize};

/// Modalidad del ranking. El orden coincide con las columnas de la tabla.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Category {
    #[default]
    Standard,
    Rapid,
    Blitz,
}

impl Category {
    pub const ALL: [Category; 3] = [Category::Standard, Category::Rapid, Category::Blitz];

    pub fn index(self) -> usize {
        self as usize
    }

    pub fn label(self) -> &'static str {
        match self {
            Category::Standard => "Standard",
            Category::Rapid => "Rapid",
            Category::Blitz => "Blitz",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Player {
    pub fide_id: u32,
    pub name: String,
    /// Código ISO-2 en minúsculas («no», «us»…).
    pub flag: String,
    /// Ratings en el orden de `Category::ALL`.
    pub ratings: [Option<f32>; 3],
    /// Ruta de la foto en 2700chess («/file/avatar?id=3100&size=120&v=…»). La FIDE no la da.
    #[serde(default)]
    pub avatar: Option<String>,
}

/// Una descarga completa: el Top 10 de cada modalidad.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Snapshot {
    pub source: String,
    /// Texto listo para mostrar bajo el título.
    pub updated: String,
    pub lists: [Vec<Player>; 3],
}

impl Snapshot {
    /// Anota por qué vía se obtuvieron los datos («2700chess · curl.exe»).
    pub fn via(mut self, method: &str) -> Self {
        self.source = format!("{} · {method}", self.source);
        self
    }
}
