import type { PlanView, Report } from "./api";

const MB = 1024 * 1024;
const exports = ["Landing Page", "Landing Page (1)", "Landing Page (2)"].map((d) => `/Users/demo/Downloads/${d}`);

/** Stand-in scan result for working on the UI in a browser. */
export const sampleReport: Report = {
  files_scanned: 156188,
  bytes_scanned: 26.4 * 1024 * MB,
  skipped_cloud_only: 12,
  skipped_dirs: ["/Users/demo/Downloads/my-project", "/Users/demo/Downloads/Some.app"],
  errors: ["/Users/demo/Downloads/broken.png: Invalid PNG signature."],
  wasted_bytes: 195.6 * MB,
  groups: [
    ...Array.from({ length: 8 }, (_, i) => ({
      size: (9 - i) * MB,
      hash: `a${i}`,
      paths: exports.map((d) => `${d}/${i + 1}.png`),
    })),
    {
      size: 1.6 * MB,
      hash: "b",
      paths: [
        "/Users/demo/Documents/MM/Archive/Mass Invoice Receipt for PO direct_v1.0.docx",
        "/Users/demo/Documents/MM/Internal Working/Workshop 3/Mass Invoice Receipt for PO direct_v1.0.docx",
      ],
    },
    {
      size: 229.7 * 1024,
      hash: "c",
      paths: ["/Users/demo/Documents/Screenshot/S__2326544.jpg", "/Users/demo/Documents/Screenshot/S__2326544_0.jpg"],
    },
  ],
  folder_groups: [
    { files: 8, size: 44 * MB, folders: exports },
    {
      files: 126,
      size: 11.4 * MB,
      folders: ["/Users/demo/Downloads/enterprise-15.0/sale_subscription", "/Users/demo/Downloads/odoo-15.0/addons/sale_subscription"],
    },
  ],
  extracted_archives: [
    {
      archive: "/Users/demo/Downloads/odoo-19.0.zip",
      archive_size: 251.5 * MB,
      extracted_to: ["/Users/demo/Downloads/odoo-19.0"],
      files: 47815,
      extracted_size: 890 * MB,
    },
    {
      archive: "/Users/demo/Downloads/Slides-20210606.zip",
      archive_size: 386 * MB,
      extracted_to: ["/Users/demo/Downloads/Slides", "/Users/demo/Documents/Slides"],
      files: 5,
      extracted_size: 390 * MB,
    },
  ],
  images_compared: 8585,
  similar_groups: [
    {
      images: [
        { path: "/Users/demo/Pictures/trip/IMG_0412.heic", size: 3.1 * MB, width: 4032, height: 3024 },
        { path: "/Users/demo/Downloads/LINE/IMG_0412.jpg", size: 412 * 1024, width: 1478, height: 1108 },
        { path: "/Users/demo/Desktop/IMG_0412 small.webp", size: 96 * 1024, width: 800, height: 600 },
      ],
    },
    {
      images: [
        { path: "/Users/demo/Pictures/cover.jpg", size: 132 * 1024, width: 1600, height: 960 },
        { path: "/Users/demo/Documents/web/cover.jpg", size: 66 * 1024, width: 1400, height: 840 },
      ],
    },
  ],
};

export const samplePlan: PlanView = {
  dest: "/Users/demo/Organized",
  total: 37917,
  left_in_place: 4,
  left_folders: 31,
  summary: {
    categories: {
      Archives: { items: 212, bytes: 3.2 * 1024 * MB },
      Documents: { items: 640, bytes: 1.1 * 1024 * MB },
      Photos: { items: 388, bytes: 210 * MB },
      Videos: { items: 21, bytes: 4.3 * 1024 * MB },
    },
    folders: { items: 143, bytes: 9.8 * 1024 * MB },
    duplicate_folders: { items: 627, bytes: 270.1 * MB },
    duplicate_files: { items: 3252, bytes: 883.1 * MB },
    extracted_zips: { items: 164, bytes: 662.6 * MB },
    similar_images: { items: 2, bytes: 508 * 1024 },
  },
  samples: [
    {
      from: "/Users/demo/Downloads/Landing Page (1)",
      to: "/Users/demo/Organized/_Duplicates/Downloads/Landing Page (1)",
      kind: "duplicate_folder",
      size: 44 * MB,
    },
    {
      from: "/Users/demo/Documents/Screenshot/S__2326544_0.jpg",
      to: "/Users/demo/Organized/_Duplicates/Documents/Screenshot/S__2326544_0.jpg",
      kind: "duplicate_file",
      size: 229.7 * 1024,
    },
    {
      from: "/Users/demo/Downloads/odoo-19.0.zip",
      to: "/Users/demo/Organized/_Duplicates/Downloads/odoo-19.0.zip",
      kind: "extracted_zip",
      size: 251.5 * MB,
    },
    {
      from: "/Users/demo/Pictures/trip",
      to: "/Users/demo/Organized/Folders/trip",
      kind: "folder",
      size: 310 * MB,
    },
    {
      from: "/Users/demo/Pictures/IMG_0412.heic",
      to: "/Users/demo/Organized/Photos/2024/05/IMG_0412.heic",
      kind: "organize",
      size: 3.1 * MB,
    },
  ],
};
